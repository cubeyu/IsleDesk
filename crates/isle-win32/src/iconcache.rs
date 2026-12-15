//! 图标流水线：DPI 档位定尺、高质量缩放、预乘 alpha 清理（去白边 halo）、LRU + 磁盘缓存。
//!
//! 解决真机 150% 缩放下的三个病：
//! 1. **发糊**：旧路径固定取 256px 再一次性 `StretchBlt` 到目标尺寸；本模块按 DPI 档
//!    选最接近且不小于目标的标准源尺寸，HALFTONE 两遍缩放（源 > 2×目标时先降到
//!    2×目标，再收到目标）。
//! 2. **比例不一致**：统一按「DIP + DPI 档 → 目标像素」定尺，画进正方形画布，四周留白一致。
//! 3. **白边**：对边缘像素反预乘（`c = c_premul / a`）后按阈值软化 alpha，再重新预乘，
//!    避免半透明边缘在深色背景上浮出一圈亮边。
//!
//! 缓存分层：
//! - 内存 LRU：容量上限（默认 64），命中搬到队首，超限逐出最旧；逐出与销毁时
//!   `DestroyIcon` 必须调到，不留句柄泄漏。
//! - 磁盘缓存：`%LOCALAPPDATA%\IsleDesk\icons\`，键 = (源路径 + mtime/size + target_px)
//!   的 FNV-1a 十六进制；单文件头写 magic / w / h / target_px，读回校验不一致当未命中
//!   并重写；损坏不 panic，目录不可写静默降级为纯内存缓存。

use core::ffi::c_void;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileAttributesExW, GetFileExInfoStandard, WIN32_FILE_ATTRIBUTE_DATA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL, HICON};

use crate::registry::wide;
use crate::surface::Dib;
use crate::RawHandle;

/// 磁盘缓存文件 magic（`ICNC`）。
const DISK_MAGIC: u32 = 0x4943_4E43;
/// 磁盘缓存格式版本。
const DISK_VERSION: u32 = 1;
/// 磁盘文件头字节数：magic + version + w + h + target_px + px_count。
const DISK_HEADER: usize = 24;

/// alpha 低于该阈值（0–255）的边缘像素按全透明清掉，避免残留亮边。
const ALPHA_FLOOR: u8 = 16;

/// 源尺寸标准档：选最小的、不小于目标像素的一档；都不够大时退回 256。
const SOURCE_LADDER: [i32; 7] = [32, 48, 64, 96, 128, 192, 256];

/// 一张目标尺寸的预乘 BGRA 位图（与现有 `Dib` 像素约定一致：u32 = B | G<<8 | R<<16 | A<<24）。
#[derive(Clone, Debug)]
pub struct IconBitmap {
    /// 预乘 BGRA 像素，长度 `w * h`。
    pub px: Vec<u32>,
    pub w: i32,
    pub h: i32,
}

/// 内存 LRU + 磁盘图标缓存。
pub struct IconCache {
    capacity: usize,
    entries: VecDeque<Entry>,
    hits: usize,
    misses: usize,
    disk_dir: Option<PathBuf>,
}

struct Entry {
    key: String,
    /// 提取出的图标句柄；逐出时 `DestroyIcon`。磁盘命中的条目句柄为 0。
    handle: RawHandle,
    bitmap: IconBitmap,
}

// ---------------------------------------------------------------------------
// DPI 档位与定尺
// ---------------------------------------------------------------------------

/// 把物理 DPI 归到四档：96 → 1.0，120 → 1.25，144 → 1.5，192 → 2.0。
///
/// 区间按档位中点取整：<108 归 1.0，108–132 归 1.25，133–168 归 1.5，>168 归 2.0。
pub fn dpi_bucket(dpi: u32) -> f32 {
    match dpi {
        d if d <= 108 => 1.0,
        d if d <= 132 => 1.25,
        d if d <= 168 => 1.5,
        _ => 2.0,
    }
}

/// DIP + DPI → 实际像素（四舍五入，至少 1px）。
pub fn target_px(dip: i32, dpi: u32) -> i32 {
    let px = (dip as f32 * dpi_bucket(dpi)).round();
    px.max(1.0) as i32
}

/// 按目标像素选源尺寸：标准档中最小且 ≥ 目标的一档；没有就 256。
fn source_ladder(target: i32) -> i32 {
    SOURCE_LADDER
        .into_iter()
        .find(|&s| s >= target)
        .unwrap_or(256)
}

// ---------------------------------------------------------------------------
// FNV-1a 缓存键
// ---------------------------------------------------------------------------

/// FNV-1a 64 位，输出十六进制小写。
fn fnv1a(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 读源文件的最后修改时间与大小（取不到则记 0/0，键仍按路径 + 目标像素分组）。
fn file_meta(path: &str) -> (u64, u64) {
    let wide = wide(path);
    let mut data: WIN32_FILE_ATTRIBUTE_DATA = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        GetFileAttributesExW(
            wide.as_ptr(),
            GetFileExInfoStandard,
            &mut data as *mut WIN32_FILE_ATTRIBUTE_DATA as *mut c_void,
        )
    };
    if ok == 0 {
        return (0, 0);
    }
    let ft = data.ftLastWriteTime;
    let mtime = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    let size = ((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64;
    (mtime, size)
}

/// 计算缓存键：源路径 + mtime/size + 目标像素。
fn cache_key(source: &str, target: i32) -> String {
    let (mtime, size) = file_meta(source);
    fnv1a(&format!("{source}\n{mtime}\n{size}\n{target}"))
}

// ---------------------------------------------------------------------------
// 预乘 alpha 清理（去 halo）
// ---------------------------------------------------------------------------

/// 由纯白 / 纯黑双底采样估计 alpha：`a = 255 − (白 − 黑)`，逐通道取最大。
///
/// 白底仍是纯白、黑底仍是纯黑，说明该点没被图标覆盖（透明背景），直接判 0；
/// 否则半透明边缘会把黑底残留当成不透明黑，在角落糊出一圈黑/亮边。
fn alpha_from_dual(white: u32, black: u32) -> u8 {
    let wr = ((white >> 16) & 0xFF) as u8;
    let wg = ((white >> 8) & 0xFF) as u8;
    let wb = (white & 0xFF) as u8;
    let br = ((black >> 16) & 0xFF) as u8;
    let bg = ((black >> 8) & 0xFF) as u8;
    let bb = (black & 0xFF) as u8;
    if wr >= 250 && wg >= 250 && wb >= 250 && br <= 5 && bg <= 5 && bb <= 5 {
        return 0;
    }
    let a_r = 255u8.saturating_sub(wr.saturating_sub(br));
    let a_g = 255u8.saturating_sub(wg.saturating_sub(bg));
    let a_b = 255u8.saturating_sub(wb.saturating_sub(bb));
    a_r.max(a_g).max(a_b)
}

/// 清理单个预乘像素：反预乘 → 阈值软化 alpha → 重新预乘。
///
/// - 反预乘：`straight = premul / a`，clamp 到 0..255；
/// - 边缘 alpha 低于 [`ALPHA_FLOOR`] 直接清零，杜绝半透明亮边；
/// - 重新预乘：`premul = straight · a`。
pub(crate) fn clean_pixel(premul: u32) -> u32 {
    let a = ((premul >> 24) & 0xFF) as f32;
    if a <= 1.0 {
        return 0;
    }
    let pr = ((premul >> 16) & 0xFF) as f32;
    let pg = ((premul >> 8) & 0xFF) as f32;
    let pb = (premul & 0xFF) as f32;

    // 反预乘：颜色按 premul / a 还原到 0..1，clamp 防止估算噪声把边缘抬亮。
    let sr = (pr / a).clamp(0.0, 1.0);
    let sg = (pg / a).clamp(0.0, 1.0);
    let sb = (pb / a).clamp(0.0, 1.0);

    let a_new = if a < ALPHA_FLOOR as f32 { 0.0 } else { a };
    if a_new <= 1.0 {
        return 0;
    }

    // 重新预乘回 0..255：premul = straight · alpha。
    let nr = (sr * a_new).round().clamp(0.0, 255.0) as u32;
    let ng = (sg * a_new).round().clamp(0.0, 255.0) as u32;
    let nb = (sb * a_new).round().clamp(0.0, 255.0) as u32;
    (a_new as u32) << 24 | nr << 16 | ng << 8 | nb
}

/// 逐像素清理一张预乘 BGRA 图。
pub(crate) fn clean_premultiply(px: &mut [u32]) {
    for p in px.iter_mut() {
        *p = clean_pixel(*p);
    }
}

// ---------------------------------------------------------------------------
// 高质量缩放（HALFTONE 两遍）
// ---------------------------------------------------------------------------

/// 把源预乘位图缩到目标正方形。
///
/// GDI `StretchBlt`/HALFTONE 在 32bpp DIB 之间不保留 alpha 通道（边缘会被抹成不透明），
/// 所以缩放放在预乘空间里做两遍可分离双线性：源 > 2×目标时先降到 2×目标，再收到目标，
/// 每遍收缩比 ≤2×，避免一遍大缩放带来的锯齿与发毛。插值在预乘通道上线性加权。
fn halftone_scale(src: &[u32], src_px: i32, dst_px: i32) -> Option<Vec<u32>> {
    if src_px <= 0 || dst_px <= 0 || src.len() != (src_px * src_px) as usize {
        return None;
    }
    let first = if src_px > 2 * dst_px {
        2 * dst_px
    } else {
        dst_px
    };
    let tmp = resize_pass(src, src_px, first);
    let out = if first == dst_px {
        tmp
    } else {
        resize_pass(&tmp, first, dst_px)
    };
    Some(out)
}

/// 单遍双线性缩放（正方形，预乘 BGRA 通道独立加权）。
fn resize_pass(src: &[u32], s: i32, d: i32) -> Vec<u32> {
    let mut out = vec![0u32; (d * d) as usize];
    let scale = s as f32 / d as f32;
    for dy in 0..d {
        let sy = ((dy as f32 + 0.5) * scale - 0.5).clamp(0.0, (s - 1) as f32);
        let y0 = sy.floor() as i32;
        let y1 = (y0 + 1).min(s - 1);
        let fy = sy - y0 as f32;
        for dx in 0..d {
            let sx = ((dx as f32 + 0.5) * scale - 0.5).clamp(0.0, (s - 1) as f32);
            let x0 = sx.floor() as i32;
            let x1 = (x0 + 1).min(s - 1);
            let fx = sx - x0 as f32;
            let p00 = src[(y0 * s + x0) as usize];
            let p10 = src[(y0 * s + x1) as usize];
            let p01 = src[(y1 * s + x0) as usize];
            let p11 = src[(y1 * s + x1) as usize];
            out[(dy * d + dx) as usize] = bilinear(p00, p10, p01, p11, fx, fy);
        }
    }
    out
}

fn lerp_channel(a: u32, b: u32, t: f32) -> f32 {
    a as f32 * (1.0 - t) + b as f32 * t
}

fn bilinear(p00: u32, p10: u32, p01: u32, p11: u32, fx: f32, fy: f32) -> u32 {
    let mut out = 0u32;
    for (shift, mask) in [(24, 0xFF), (16, 0xFF), (8, 0xFF), (0, 0xFF)] {
        let c00 = (p00 >> shift) & mask;
        let c10 = (p10 >> shift) & mask;
        let c01 = (p01 >> shift) & mask;
        let c11 = (p11 >> shift) & mask;
        let top = lerp_channel(c00, c10, fx);
        let bottom = lerp_channel(c01, c11, fx);
        let v = lerp_channel(top as u32, bottom as u32, fy);
        let v = v.round().clamp(0.0, 255.0) as u32;
        out |= v << shift;
    }
    out
}

/// 把一枚 HICON 光栅化成目标尺寸的预乘位图。句柄仍由缓存条目持有，不在此销毁。
fn rasterize(icon: RawHandle, src_px: i32, dst_px: i32) -> Option<IconBitmap> {
    let mut white = Dib::new(src_px, src_px)?;
    let mut black = Dib::new(src_px, src_px)?;
    for p in white.pixels() {
        *p = 0xFFFF_FFFF;
    }
    for p in black.pixels() {
        *p = 0xFF00_0000;
    }
    unsafe {
        let _ = DrawIconEx(
            white.hdc() as HDC,
            0,
            0,
            icon as HICON,
            src_px,
            src_px,
            0,
            std::ptr::null_mut(),
            DI_NORMAL,
        );
        let _ = DrawIconEx(
            black.hdc() as HDC,
            0,
            0,
            icon as HICON,
            src_px,
            src_px,
            0,
            std::ptr::null_mut(),
            DI_NORMAL,
        );
    }

    let wpx = white.pixels().to_vec();
    let bpx = black.pixels().to_vec();
    let mut src: Vec<u32> = Vec::with_capacity(wpx.len());
    for (w, b) in wpx.iter().zip(bpx.iter()) {
        let a = alpha_from_dual(*w, *b);
        let premul = if a == 0 {
            0
        } else {
            let br = (*b >> 16) & 0xFF;
            let bg = (*b >> 8) & 0xFF;
            let bb = *b & 0xFF;
            (u32::from(a) << 24) | (br << 16) | (bg << 8) | bb
        };
        src.push(clean_pixel(premul));
    }

    let mut out = halftone_scale(&src, src_px, dst_px)?;
    clean_premultiply(&mut out);
    Some(IconBitmap {
        px: out,
        w: dst_px,
        h: dst_px,
    })
}

// ---------------------------------------------------------------------------
// 磁盘缓存
// ---------------------------------------------------------------------------

/// 解析磁盘缓存目录；`LOCALAPPDATA` 缺失或目录不可写时返回 `None`（静默降级纯内存）。
fn resolve_disk_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(base).join("IsleDesk").join("icons");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn disk_save(dir: &Path, key: &str, bmp: &IconBitmap) -> std::io::Result<()> {
    let path = dir.join(format!("{key}.icn"));
    let mut buf = Vec::with_capacity(DISK_HEADER + bmp.px.len() * 4);
    buf.extend_from_slice(&DISK_MAGIC.to_le_bytes());
    buf.extend_from_slice(&DISK_VERSION.to_le_bytes());
    buf.extend_from_slice(&bmp.w.to_le_bytes());
    buf.extend_from_slice(&bmp.h.to_le_bytes());
    buf.extend_from_slice(&bmp.w.to_le_bytes()); // target_px 与正方形边长一致
    buf.extend_from_slice(&(bmp.px.len() as u32).to_le_bytes());
    for p in &bmp.px {
        buf.extend_from_slice(&p.to_le_bytes());
    }
    std::fs::write(path, buf)
}

/// 读磁盘缓存；magic / 版本 / 尺寸 / 像素长度任一不一致或文件损坏都返回 `None`，不 panic。
fn disk_load(dir: &Path, key: &str, target: i32) -> Option<IconBitmap> {
    let path = dir.join(format!("{key}.icn"));
    let Ok(bytes) = std::fs::read(&path) else {
        return None;
    };
    if bytes.len() < DISK_HEADER {
        return None;
    }
    let mut off = 0usize;
    let mut take_u32 = || -> Option<u32> {
        let chunk = bytes.get(off..off + 4)?;
        off += 4;
        Some(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
    };

    let magic = take_u32()?;
    let version = take_u32()?;
    let w = take_u32()? as i32;
    let h = take_u32()? as i32;
    let stored_target = take_u32()? as i32;
    let count = take_u32()? as usize;

    if magic != DISK_MAGIC || version != DISK_VERSION {
        return None;
    }
    if w <= 0 || h <= 0 || stored_target != target || count == 0 {
        return None;
    }
    if bytes.len() != DISK_HEADER + count * 4 {
        return None;
    }

    let mut px = Vec::with_capacity(count);
    for i in 0..count {
        let start = DISK_HEADER + i * 4;
        let chunk = bytes.get(start..start + 4)?;
        px.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Some(IconBitmap { px, w, h })
}

// ---------------------------------------------------------------------------
// IconCache
// ---------------------------------------------------------------------------

impl IconCache {
    /// 新建缓存。`capacity` 为内存 LRU 上限；传 0 按 1 处理。
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: VecDeque::new(),
            hits: 0,
            misses: 0,
            disk_dir: resolve_disk_dir(),
        }
    }

    /// 取图标：先内存 LRU，再磁盘，最后按需提取。命中返回位图副本。
    pub fn get(&mut self, source: &str, target_px: i32) -> Option<IconBitmap> {
        let target = target_px.max(1);
        let key = cache_key(source, target);

        // 内存命中：搬到队首。
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            let entry = self.entries.remove(pos)?;
            self.entries.push_front(entry);
            self.hits += 1;
            return Some(self.entries.front()?.bitmap.clone());
        }

        // 磁盘命中：装进内存（句柄记 0，不再持有提取句柄）。
        if let Some(dir) = &self.disk_dir {
            if let Some(bitmap) = disk_load(dir, &key, target) {
                self.insert(key, 0, bitmap.clone());
                self.hits += 1;
                return Some(bitmap);
            }
        }

        // 未命中：按目标像素选源尺寸提取，光栅化后进缓存。
        let src_px = source_ladder(target);
        let handle = crate::apps::extract_icon_at(source, src_px)?;
        let bitmap = match rasterize(handle, src_px, target) {
            Some(b) => b,
            None => {
                crate::apps::destroy_icon(handle);
                self.misses += 1;
                return None;
            }
        };
        self.insert(key, handle, bitmap.clone());
        self.misses += 1;
        Some(bitmap)
    }

    /// `(命中次数, 未命中次数)`。
    pub fn stats(&self) -> (usize, usize) {
        (self.hits, self.misses)
    }

    fn insert(&mut self, key: String, handle: RawHandle, bitmap: IconBitmap) {
        // 同键重复插入：先摘掉旧条目（句柄随旧条目销毁），再搬到队首，符合 LRU 语义。
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            if let Some(old) = self.entries.remove(pos) {
                crate::apps::destroy_icon(old.handle);
            }
        }
        self.entries.push_front(Entry {
            key,
            handle,
            bitmap,
        });
        while self.entries.len() > self.capacity {
            let Some(old) = self.entries.pop_back() else {
                break;
            };
            crate::apps::destroy_icon(old.handle);
        }
        if let Some(dir) = &self.disk_dir {
            // 磁盘写失败不影响内存缓存；损坏路径下次读回时会被当未命中重写。
            if let Some(front) = self.entries.front() {
                let _ = disk_save(dir, &front.key, &front.bitmap);
            }
        }
    }
}

impl Drop for IconCache {
    fn drop(&mut self) {
        for entry in &self.entries {
            crate::apps::destroy_icon(entry.handle);
        }
    }
}

// ---------------------------------------------------------------------------
// 单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("isledesk-icon-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn dpi_bucket_maps_standard_dpis() {
        assert_eq!(dpi_bucket(96), 1.0);
        assert_eq!(dpi_bucket(120), 1.25);
        assert_eq!(dpi_bucket(144), 1.5);
        assert_eq!(dpi_bucket(192), 2.0);
        // 边界与兜底
        assert_eq!(dpi_bucket(0), 1.0);
        assert_eq!(dpi_bucket(108), 1.0);
        assert_eq!(dpi_bucket(132), 1.25);
        assert_eq!(dpi_bucket(168), 1.5);
        assert_eq!(dpi_bucket(240), 2.0);
    }

    #[test]
    fn target_px_rounds_to_bucket_pixels() {
        // 150% 下 60 DIP = 90 px
        assert_eq!(target_px(60, 144), 90);
        assert_eq!(target_px(60, 96), 60);
        assert_eq!(target_px(40, 120), 50);
        assert_eq!(target_px(48, 192), 96);
        assert_eq!(target_px(0, 144), 1, "至少 1px");
    }

    #[test]
    fn lru_hits_move_to_front_and_evict_oldest() {
        let dir = test_dir("lru-order");
        let mut cache = IconCache::new(2);
        cache.disk_dir = Some(dir);
        let bmp = |v: u32| IconBitmap {
            px: vec![v; 4],
            w: 2,
            h: 2,
        };

        cache.insert("a".to_string(), 0, bmp(1));
        cache.insert("b".to_string(), 0, bmp(2));
        // 再次插入 a（命中）→ a 搬到队首；再插 c → 队尾 b 被逐出
        cache.insert("a".to_string(), 0, bmp(1));
        cache.insert("c".to_string(), 0, bmp(3));

        let order: Vec<&str> = cache.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(
            order,
            vec!["c", "a"],
            "最新插入 c 在队首，被再次命中的 a 次之，b 已逐出"
        );
        assert!(!order.contains(&"b"));
        assert_eq!(cache.entries.len(), 2);
    }

    #[test]
    fn lru_respects_capacity() {
        let dir = test_dir("lru-cap");
        let mut cache = IconCache::new(3);
        cache.disk_dir = Some(dir);
        for i in 0..5 {
            cache.insert(
                format!("k{i}"),
                0,
                IconBitmap {
                    px: vec![i; 4],
                    w: 2,
                    h: 2,
                },
            );
        }
        assert_eq!(cache.entries.len(), 3, "超出容量的条目必须逐出");
        let keys: Vec<&str> = cache.entries.iter().map(|e| e.key.as_str()).collect();
        assert!(keys.contains(&"k4") && keys.contains(&"k3") && keys.contains(&"k2"));
        assert!(!keys.contains(&"k0") && !keys.contains(&"k1"));
    }

    #[test]
    fn disk_cache_roundtrip_is_consistent() {
        let dir = test_dir("disk-roundtrip");
        let mut a = IconCache::new(4);
        a.disk_dir = Some(dir.clone());
        let original = IconBitmap {
            px: vec![0xFF11_2233, 0x0044_5566, 0xFF77_8899, 0xFFAA_BBCC],
            w: 2,
            h: 2,
        };
        let key = cache_key("roundtrip-src", 2);
        a.insert(key.clone(), 0, original.clone());

        // 新实例从磁盘读回，像素必须一致。
        let mut b = IconCache::new(4);
        b.disk_dir = Some(dir);
        let loaded = disk_load(b.disk_dir.as_ref().unwrap(), &key, 2).expect("磁盘往返应命中");
        assert_eq!(loaded.px, original.px);
        assert_eq!((loaded.w, loaded.h), (2, 2));
    }

    #[test]
    fn disk_cache_corrupt_file_degrades_without_panic() {
        let dir = test_dir("disk-corrupt");
        let mut a = IconCache::new(4);
        a.disk_dir = Some(dir.clone());
        let key = cache_key("corrupt-src", 2);
        a.insert(
            key.clone(),
            0,
            IconBitmap {
                px: vec![1; 4],
                w: 2,
                h: 2,
            },
        );

        // 把文件头砸坏：magic 不一致必须当未命中，不 panic。
        let path = dir.join(format!("{key}.icn"));
        std::fs::write(&path, vec![0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02]).unwrap();
        assert!(disk_load(&dir, &key, 2).is_none(), "损坏文件应降级为未命中");

        // 截断到不足文件头也不得 panic。
        std::fs::write(&path, vec![0x49, 0x43]).unwrap();
        assert!(disk_load(&dir, &key, 2).is_none());

        // 重写后应能正常读回。
        a.insert(
            key.clone(),
            0,
            IconBitmap {
                px: vec![7; 4],
                w: 2,
                h: 2,
            },
        );
        let loaded = disk_load(&dir, &key, 2).expect("重写后应命中");
        assert_eq!(loaded.px, vec![7; 4]);
    }

    #[test]
    fn dehalo_does_not_lift_dark_edge_color() {
        // 直线深色 RGB(20,20,20)，半透明 a=128 → 预乘 (10,10,10)。
        let premul = (128u32) << 24 | (10u32) << 16 | (10u32) << 8 | 10u32;
        let cleaned = clean_pixel(premul);
        let a = (cleaned >> 24) & 0xFF;
        assert!(a > 0, "半透明边缘不应被整像素清零");
        let r = (cleaned >> 16) & 0xFF;
        // 反预乘还原直线色，必须仍是深色，不能被拉成白边。
        let straight_r = r as f32 / a as f32 * 255.0;
        assert!(straight_r <= 24.0, "边缘直线色被拉亮：{straight_r:.1}");
    }

    #[test]
    fn clean_premultiply_zeroes_tiny_alpha() {
        // 极低 alpha 的残留边缘：清理后整像素清零，避免亮边。
        let tiny = (8u32) << 24 | (200u32) << 16 | 200u32 << 8 | 200u32;
        assert_eq!(clean_pixel(tiny), 0);

        let mut px = vec![tiny, 0xFF11_2233];
        clean_premultiply(&mut px);
        assert_eq!(px[0], 0);
        assert_ne!(px[1], 0);
    }

    // --- 临时 QA 导出：新旧两条路径各渲一张 90px 原始 BGRA bin，供对比脚本合成 ---
    // 32bpp BMP 回读时 alpha 会被强制成不透明，透明角落落成黑块；这里直接落原始像素，
    // 由 PowerShell 用 LockBits 建 32bpp ARGB 位图，保住透明通道以暴露白/亮边。

    fn write_raw(path: &Path, px: &[u32], w: i32, h: i32) {
        let mut out = Vec::with_capacity(8 + px.len() * 4);
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        for p in px {
            out.extend_from_slice(&p.to_le_bytes());
        }
        let _ = std::fs::write(path, out);
    }

    #[test]
    fn dump_compare_icons() {
        let Some(dir) = std::env::var_os("ISLEDESK_ICON_DUMP") else {
            return;
        };
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).ok();
        let exe = format!(
            "{}\\explorer.exe",
            std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string())
        );
        let target = 90;

        // 旧路径：复刻 dock.rs::icon_bitmap —— 256px HICON 直接 DrawIconEx 到目标尺寸，
        // 双底采样估 alpha，黑底结果当预乘色。
        if let Some(icon) = crate::apps::extract_icon(&exe) {
            let mut white = Dib::new(target, target).expect("white DIB");
            let mut black = Dib::new(target, target).expect("black DIB");
            for p in white.pixels() {
                *p = 0xFFFF_FFFF;
            }
            for p in black.pixels() {
                *p = 0xFF00_0000;
            }
            unsafe {
                let _ = DrawIconEx(
                    white.hdc() as HDC,
                    0,
                    0,
                    icon as HICON,
                    target,
                    target,
                    0,
                    std::ptr::null_mut(),
                    DI_NORMAL,
                );
                let _ = DrawIconEx(
                    black.hdc() as HDC,
                    0,
                    0,
                    icon as HICON,
                    target,
                    target,
                    0,
                    std::ptr::null_mut(),
                    DI_NORMAL,
                );
            }
            let wpx = white.pixels().to_vec();
            let bpx = black.pixels().to_vec();
            let mut old = Vec::with_capacity(bpx.len());
            for (w, b) in wpx.iter().zip(bpx.iter()) {
                let a = alpha_from_dual(*w, *b);
                old.push(if a == 0 {
                    0
                } else {
                    (u32::from(a) << 24)
                        | (((*b >> 16) & 0xFF) << 16)
                        | (((*b >> 8) & 0xFF) << 8)
                        | (*b & 0xFF)
                });
            }
            write_raw(&dir.join("old.bin"), &old, target, target);
            crate::apps::destroy_icon(icon);
        }

        // 新路径：图标缓存流水线（DPI 档定尺 + HALFTONE 两遍 + 去 halo）。
        let mut cache = IconCache::new(4);
        cache.disk_dir = None;
        if let Some(bmp) = cache.get(&exe, target) {
            write_raw(&dir.join("new.bin"), &bmp.px, bmp.w, bmp.h);
        }
    }
}
