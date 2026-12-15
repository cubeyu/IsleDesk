//! 图标帧缓存：内存 LRU + 磁盘缓存 + DPI 档位。
//!
//! 分工：
//! - 本模块只回答"给定可执行文件路径与目标边长，给我一帧预乘 BGRA"。
//!   第一次真的去 [`crate::apps`] 提取 + 栅格化，之后命中内存 LRU，冷启动命中磁盘。
//! - 提取与栅格化留在 `apps`，本模块不直接碰 Win32：LRU、键、档位、量化、重采样
//!   都是纯逻辑，能在 `cargo test` 里直接跑。
//!
//! 为什么要逐尺寸：`.ico` 里每个尺寸都是应用作者单独调过的（Windows 自己也是按目标
//! 尺寸挑帧的）。拿 256 帧缩到 60 px 会同时丢掉设计师的逐尺寸光学修正——这就是
//! "6 个图标比例不一致"的来源；而且 GDI 的 `DrawIconEx` 缩放不做正确的滤波，
//! 边缘会糊、半透明边缘会留白边。所以缓存键是 `(源文件, 物理边长)`，每个边长都是
//! 该尺寸的原生帧。
//!
//! 磁盘缓存键里带源文件的修改时间与大小：程序升级、图标被替换，键就变了，自动失效，
//! 不需要用户手动清缓存。

use std::collections::HashMap;
use std::fs;
use std::hash::Hash;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::apps::{self, Frame};

/// 四档 DPI 缩放，对应设计稿的 100% / 125% / 150% / 200%。
pub const DPI_BUCKETS: [(u32, f64); 4] = [(96, 1.0), (120, 1.25), (144, 1.5), (192, 2.0)];

/// 档位锚点（DIP）：基础图标、中间态、悬停放大。Dock 的悬停弹簧逐帧改边长，
/// 吸附到这三个锚点上，一条 Dock 一次动画最多占 3 个缓存条目。
pub const SCALE_ANCHORS_DIP: [i32; 3] = [40, 50, 60];

/// 磁盘缓存格式版本。提取或栅格化算法改了就 +1，旧文件自然读不出来。
pub const CACHE_VERSION: u32 = 1;

/// 缓存目录里最多留多少个文件，超出按最后写入时间删最旧的。
const DISK_MAX_FILES: usize = 512;

/// 离 `dpi` 最近的档位，返回 `(档位 DPI, 缩放系数)`。
pub fn bucket_for_dpi(dpi: u32) -> (u32, f64) {
    let dpi = dpi.max(96);
    DPI_BUCKETS
        .iter()
        .copied()
        .min_by_key(|(bucket, _)| bucket.abs_diff(dpi))
        .unwrap_or((96, 1.0))
}

/// `dpi` 落在哪一档（缩放系数）。
pub fn bucket_scale(dpi: u32) -> f64 {
    bucket_for_dpi(dpi).1
}

/// `dpi` 规整到档位 DPI。诊断日志里报"实际 144 / 档位 150%"用。
pub fn anchor_dpi(dpi: u32) -> u32 {
    bucket_for_dpi(dpi).0
}

/// DIP → 物理像素（四舍五入，至少 1）。
pub fn px_for_dip(dip: i32, dpi: u32) -> i32 {
    let px = (f64::from(dip) * f64::from(dpi.max(96)) / 96.0).round() as i32;
    px.max(1)
}

/// 把动画中逐帧变化的边长吸附到档位锚点。
///
/// 取"不小于 `px` 的最近锚点"：宁可用大一点的帧让上层缩一点点，也不要用小帧放大
/// （放大才会糊）。超出最大锚点时原样返回。
pub fn quantize_px(px: i32, dpi: u32) -> i32 {
    let px = px.max(1);
    for dip in SCALE_ANCHORS_DIP {
        let anchor = px_for_dip(dip, dpi);
        if anchor >= px {
            return anchor;
        }
    }
    px
}

/// 源文件指纹：修改时间 + 长度。取不到就当"没有指纹"，键里退化为 0。
fn fingerprint(path: &str) -> (u64, u64) {
    match fs::metadata(path) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (mtime, meta.len())
        }
        Err(_) => (0, 0),
    }
}

/// FNV-1a 64。用固定算法而不是 `DefaultHasher`：磁盘缓存要跨进程、跨版本稳定。
fn fnv1a64(bytes: impl AsRef<[u8]>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes.as_ref() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 缓存键：路径（大小写归一）+ 源文件指纹 + 边长 + 格式版本。
pub fn cache_key(path: &str, px: i32, version: u32) -> u64 {
    let mut buf = Vec::with_capacity(path.len() + 32);
    for byte in path.as_bytes() {
        // Windows 路径大小写不敏感，统一小写，避免 C:\ 与 c:\ 打两份缓存。
        buf.push(byte.to_ascii_lowercase());
    }
    let (mtime, len) = fingerprint(path);
    buf.extend_from_slice(&mtime.to_le_bytes());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&(px.max(1) as u32).to_le_bytes());
    buf.extend_from_slice(&version.to_le_bytes());
    fnv1a64(&buf)
}

/// 最近最少使用缓存。容量很小（一条 Dock 十几个图标 × 三个锚点），
/// 所以淘汰直接线性扫最小 tick，不引额外依赖。
#[derive(Debug)]
pub struct LruCache<K, V> {
    cap: usize,
    tick: u64,
    map: HashMap<K, (V, u64)>,
}

impl<K: Eq + Hash + Clone, V: Clone> LruCache<K, V> {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            tick: 0,
            map: HashMap::new(),
        }
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// 取一帧，并把它标成"刚用过"。
    pub fn get(&mut self, key: &K) -> Option<V> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.map.get_mut(key)?;
        entry.1 = tick;
        Some(entry.0.clone())
    }

    pub fn insert(&mut self, key: K, value: V) {
        self.tick += 1;
        self.map.insert(key, (value, self.tick));
        while self.map.len() > self.cap {
            if let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, (_, tick))| *tick)
                .map(|(k, _)| k.clone())
            {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }
}

/// 磁盘缓存：一个目录，一条记录一个文件，写入用"临时文件 + rename"保证原子。
#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
    version: u32,
}

/// 磁盘记录头：魔数 + 版本 + 宽 + 高。
const DISK_MAGIC: &[u8; 8] = b"ISLEICON";
const DISK_HEADER_LEN: usize = 8 + 4 + 4 + 4;

impl DiskCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            version: CACHE_VERSION,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 记录路径。版本进文件名，换算法后旧文件不会读到。
    pub fn entry_path(&self, key: u64) -> PathBuf {
        self.root.join(format!("v{}-{key:016x}.isc", self.version))
    }

    /// 读一条记录；文件缺失、头不对、长度不匹配都当未命中（不报错）。
    pub fn load(&self, key: u64) -> Option<Frame> {
        let bytes = fs::read(self.entry_path(key)).ok()?;
        if bytes.len() < DISK_HEADER_LEN || &bytes[..8] != DISK_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
        if version != self.version {
            return None;
        }
        let w = i32::from_le_bytes(bytes[12..16].try_into().ok()?);
        let h = i32::from_le_bytes(bytes[16..20].try_into().ok()?);
        if w <= 0 || h <= 0 {
            return None;
        }
        let count = (w as usize).checked_mul(h as usize)?;
        let body = &bytes[DISK_HEADER_LEN..];
        if body.len() != count * 4 {
            return None;
        }
        let mut px = Vec::with_capacity(count);
        for chunk in body.chunks_exact(4) {
            px.push(u32::from_le_bytes(chunk.try_into().ok()?));
        }
        Some(Frame { w, h, px })
    }

    /// 写一条记录。先写 `.tmp` 再 rename，进程半路被杀也不会留半条记录。
    pub fn store(&self, key: u64, frame: &Frame) -> io::Result<()> {
        if frame.w <= 0 || frame.h <= 0 || frame.px.len() != (frame.w * frame.h) as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "icon frame shape mismatch",
            ));
        }
        fs::create_dir_all(&self.root)?;
        let mut bytes = Vec::with_capacity(DISK_HEADER_LEN + frame.px.len() * 4);
        bytes.extend_from_slice(DISK_MAGIC);
        bytes.extend_from_slice(&self.version.to_le_bytes());
        bytes.extend_from_slice(&frame.w.to_le_bytes());
        bytes.extend_from_slice(&frame.h.to_le_bytes());
        for value in &frame.px {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let final_path = self.entry_path(key);
        let tmp_path = final_path.with_extension("isc.tmp");
        fs::write(&tmp_path, &bytes)?;
        fs::rename(&tmp_path, &final_path)
    }

    /// 把目录里的记录数量压到 `DISK_MAX_FILES` 以内，按最后写入时间删最旧的。
    /// 返回删掉的文件数。
    pub fn prune(&self) -> usize {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return 0;
        };
        let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let is_cache = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e == "isc" || e == "tmp")
                .unwrap_or(false);
            if !is_cache {
                continue;
            }
            let stamp = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            files.push((stamp, path));
        }
        if files.len() <= DISK_MAX_FILES {
            return 0;
        }
        files.sort_by_key(|(stamp, _)| *stamp);
        let overflow = files.len() - DISK_MAX_FILES;
        let mut removed = 0;
        for (_, path) in files.into_iter().take(overflow) {
            if fs::remove_file(path).is_ok() {
                removed += 1;
            }
        }
        removed
    }
}

/// 缓存键。源文件用指纹而不是路径本身，改版自动失效。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub source: u64,
    pub px: i32,
}

/// 命中统计，给 `--diagnose` / 日志用：内存命中 / 磁盘命中 / 真的重新提取。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub memory_hits: u64,
    pub disk_hits: u64,
    pub extract_misses: u64,
}

impl Stats {
    pub fn total(&self) -> u64 {
        self.memory_hits + self.disk_hits + self.extract_misses
    }

    /// "没白跑"的比例：内存 + 磁盘命中占全部请求。
    pub fn hit_ratio(&self) -> f64 {
        let total = self.total();
        if total == 0 {
            0.0
        } else {
            (self.memory_hits + self.disk_hits) as f64 / total as f64
        }
    }
}

/// 图标帧缓存的对外门面。
#[derive(Debug)]
pub struct IconCache {
    mem: LruCache<Key, Frame>,
    disk: Option<DiskCache>,
    stats: Stats,
}

impl IconCache {
    /// `mem_cap` 是内存里最多放几帧；`disk_root` 为 `None` 时只用内存。
    pub fn new(mem_cap: usize, disk_root: Option<PathBuf>) -> Self {
        Self {
            mem: LruCache::new(mem_cap),
            disk: disk_root.map(DiskCache::new),
            stats: Stats::default(),
        }
    }

    /// 默认配置：256 帧内存 + 磁盘缓存落在 `dir`。
    pub fn with_disk(dir: impl Into<PathBuf>) -> Self {
        Self::new(256, Some(dir.into()))
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    pub fn memory_len(&self) -> usize {
        self.mem.len()
    }

    /// 取某路径在 `px` 边长的图标帧（预乘 BGRA）。命中不了的才会真的去提取。
    pub fn frame(&mut self, path: &str, px: i32) -> Option<Frame> {
        let px = px.max(1);
        let key = Key {
            source: cache_key(path, px, CACHE_VERSION),
            px,
        };
        if let Some(hit) = self.mem.get(&key) {
            self.stats.memory_hits += 1;
            return Some(hit);
        }
        if let Some(disk) = &self.disk {
            if let Some(hit) = disk.load(key.source) {
                self.stats.disk_hits += 1;
                self.mem.insert(key, hit.clone());
                return Some(hit);
            }
        }
        self.stats.extract_misses += 1;
        let frame = apps::icon_frame_from_path(path, px)?;
        if let Some(disk) = &self.disk {
            // 写盘失败只影响下次冷启动，不影响这一帧的显示。
            let _ = disk.store(key.source, &frame);
        }
        self.mem.insert(key, frame.clone());
        Some(frame)
    }

    /// 某个 DIP 边长在当前 DPI 下的帧（先按档位锚点量化）。
    pub fn frame_for_dip(&mut self, path: &str, dip: i32, dpi: u32) -> Option<Frame> {
        let px = quantize_px(px_for_dip(dip, dpi), dpi);
        self.frame(path, px)
    }

    /// Dock 一条槽位要的两帧：静止态与悬停态。
    pub fn pair_for_dock(
        &mut self,
        path: &str,
        dpi: u32,
        icon_dip: i32,
        hover_dip: i32,
    ) -> (Option<Frame>, Option<Frame>) {
        (
            self.frame_for_dip(path, icon_dip, dpi),
            self.frame_for_dip(path, hover_dip, dpi),
        )
    }

    pub fn clear_memory(&mut self) {
        self.mem.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: i32, h: i32, value: u32) -> Frame {
        Frame {
            w,
            h,
            px: vec![value; (w * h) as usize],
        }
    }

    #[test]
    fn dpi_buckets_cover_the_four_design_steps() {
        assert_eq!(bucket_for_dpi(96), (96, 1.0));
        assert_eq!(bucket_for_dpi(120), (120, 1.25));
        assert_eq!(bucket_for_dpi(144), (144, 1.5));
        assert_eq!(bucket_for_dpi(192), (192, 2.0));
        // 非标档位就近归类：168 落在 150% 与 200% 之间，取更近的 150%。
        assert_eq!(anchor_dpi(168), 144);
        assert_eq!(anchor_dpi(180), 192);
        // 低于 100% 的一律按 100%。
        assert_eq!(anchor_dpi(72), 96);
    }

    #[test]
    fn px_for_dip_matches_the_metrics_formula() {
        assert_eq!(px_for_dip(40, 96), 40);
        assert_eq!(px_for_dip(40, 120), 50);
        assert_eq!(px_for_dip(40, 144), 60);
        assert_eq!(px_for_dip(40, 192), 80);
        assert_eq!(px_for_dip(60, 144), 90);
        assert_eq!(px_for_dip(0, 144), 1, "边长不能退化成 0");
    }

    #[test]
    fn quantize_snaps_to_anchor_never_shrinks() {
        // 150% 下三个锚点是 60 / 75 / 90。
        assert_eq!(quantize_px(60, 144), 60);
        assert_eq!(
            quantize_px(61, 144),
            75,
            "略超锚点就抬到下一个，绝不用小帧放大"
        );
        assert_eq!(quantize_px(75, 144), 75);
        assert_eq!(quantize_px(76, 144), 90);
        assert_eq!(quantize_px(90, 144), 90);
        assert_eq!(quantize_px(91, 144), 91, "超出最大锚点原样返回");
    }

    #[test]
    fn lru_evicts_the_least_recently_used() {
        let mut cache: LruCache<u32, u32> = LruCache::new(2);
        cache.insert(1, 10);
        cache.insert(2, 20);
        assert_eq!(cache.get(&1), Some(10), "取一次 1，2 就成为最旧");
        cache.insert(3, 30);
        assert_eq!(cache.get(&2), None, "2 应被淘汰");
        assert_eq!(cache.get(&1), Some(10));
        assert_eq!(cache.get(&3), Some(30));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn lru_capacity_is_at_least_one() {
        let mut cache: LruCache<u32, u32> = LruCache::new(0);
        cache.insert(1, 10);
        cache.insert(2, 20);
        assert_eq!(cache.cap(), 1);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&2), Some(20));
    }

    #[test]
    fn cache_key_changes_with_size_and_version() {
        let a = cache_key("C:\\Windows\\notepad.exe", 60, 1);
        let b = cache_key("C:\\Windows\\notepad.exe", 90, 1);
        let c = cache_key("C:\\Windows\\notepad.exe", 60, 2);
        assert_ne!(a, b, "不同边长必须是不同条目");
        assert_ne!(a, c, "算法版本变了要换键");
        // 路径大小写不敏感：两种写法命中同一条。
        assert_eq!(
            cache_key("C:\\Windows\\Notepad.exe", 60, 1),
            cache_key("c:\\windows\\notepad.exe", 60, 1)
        );
    }

    #[test]
    fn disk_cache_round_trip_and_rejects_short_file() {
        let dir = std::env::temp_dir().join(format!("isledesk-iconcache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let disk = DiskCache::new(&dir);
        let f = frame(4, 3, 0x7f10_2030);
        disk.store(42, &f).expect("写入磁盘缓存");
        let loaded = disk.load(42).expect("读回磁盘缓存");
        assert_eq!(loaded.w, 4);
        assert_eq!(loaded.h, 3);
        assert_eq!(loaded.px, f.px);

        // 长度对不上的记录当未命中，不能把坏数据当成图标画上去。
        fs::write(disk.entry_path(7), b"ISLEICON\x01\x00\x00\x00").expect("写坏记录");
        assert!(disk.load(7).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_cache_version_mismatch_is_a_miss() {
        let dir = std::env::temp_dir().join(format!("isledesk-iconcache-v-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut older = DiskCache::new(&dir);
        older.store(1, &frame(2, 2, 0xff00_0000)).expect("写入");
        older.version = CACHE_VERSION + 1;
        assert!(older.load(1).is_none(), "版本变了必须当未命中");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_keeps_the_newest_files() {
        let dir = std::env::temp_dir().join(format!("isledesk-iconcache-p-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let disk = DiskCache::new(&dir);
        for key in 0..(DISK_MAX_FILES + 20) as u64 {
            disk.store(key, &frame(1, 1, 0xff00_0000)).expect("写入");
        }
        // 同一秒内建的文件 mtime 可能相同，这里只验证"不会继续增长"。
        disk.prune();
        let left = fs::read_dir(&dir).map(|it| it.count()).unwrap_or(0);
        assert!(left <= DISK_MAX_FILES, "prune 之后仍有 {left} 个文件");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stats_hit_ratio_is_zero_without_traffic() {
        let stats = Stats::default();
        assert_eq!(stats.hit_ratio(), 0.0);
        let stats = Stats {
            memory_hits: 3,
            disk_hits: 1,
            extract_misses: 4,
        };
        assert_eq!(stats.total(), 8);
        assert!((stats.hit_ratio() - 0.5).abs() < f64::EPSILON);
    }
}
