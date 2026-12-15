//! 岛里的「正在播放」内容源。
//!
//! 两条链路，按可靠性从高到低：
//! 1. **GSMTC**（`Windows.Media.Control`）：标题 / 歌手 / 来源 AppUserModelId /
//!    时间轴 / 播放状态 / 封面缩略图，一次读齐。
//! 2. **Core Audio 会话**（`IAudioSessionManager2`）：GSMTC 拿不到时（老播放器、
//!    网页媒体会话没注册 SMTC）只能回答"哪个应用在出声"。Windows **没有**在
//!    会话层暴露曲目元数据的接口：`IAudioSessionControl2` 只有
//!    `GetState/GetProcessId/IsSystemSoundsSession`，没有 `GetMediaType`；
//!    所以这一层只能给出进程名，`artist` 为空、`artwork_rgba` 为 `None`，
//!    并用 [`Track::source`] 标成 [`Source::AudioSession`]，让上层自己决定
//!    显示"某某 正在播放"还是直接不显示。**不编造标题。**
//!
//! 约定（与 crate 其他模块一致）：
//! - 读不到就 `None`，不 panic、不重试、不缓存；
//! - 会阻塞（`IAsyncOperation` 有界等待，400 ms 上限），只允许后台线程调用，
//!   UI 线程不要直接调；
//! - 封面统一缩到 [`ARTWORK_PX`]×[`ARTWORK_PX`]，格式 **BGRA 预乘**
//!   （`WICBitmapPixelFormat32bppPBGRA`），正好是 `isle_core::paint::Rgba`
//!   画布的内存布局，上层可以直接 `blit`，不需要再做 alpha 预乘。

use std::time::{Duration, Instant};

use windows::core::{Interface, HSTRING};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICFormatConverter,
    IWICImagingFactory, IWICStream, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, IStream, CLSCTX_INPROC_SERVER};
use windows_future::{AsyncStatus, IAsyncOperation};

use crate::volume;

/// 封面边长（物理像素，仅用于缩略图；绘制尺寸见排版说明，DPI 缩放由上层做）。
pub const ARTWORK_PX: usize = 56;

/// 封面缓冲区长度。
pub const ARTWORK_BYTES: usize = ARTWORK_PX * ARTWORK_PX * 4;

/// 数据来自哪条链路。上层据此决定文案口径。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// GSMTC：元数据完整（标题/歌手/封面都可能齐）。
    #[default]
    SystemMedia,
    /// Core Audio 会话兜底：**只有应用身份是真的**，标题是进程名，歌手为空。
    AudioSession,
}

impl Source {
    /// 给日志 / 自测用的一行说明。
    pub fn label(self) -> &'static str {
        match self {
            Source::SystemMedia => "GSMTC",
            Source::AudioSession => "音频会话兜底（仅进程名）",
        }
    }
}

/// 一次读取得到的播放快照。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// 曲目标题；`Source::AudioSession` 下是进程名。
    pub title: String,
    /// 歌手；取不到为空串（兜底链路恒为空）。
    pub artist: String,
    /// 来源应用标识：GSMTC 给 AppUserModelId，兜底给 exe 全路径。
    pub app_id: String,
    /// 56×56 BGRA 预乘封面，长度恒为 [`ARTWORK_BYTES`]；取不到为 `None`。
    pub artwork_rgba: Option<Vec<u8>>,
    /// 是否正在播放（暂停的会话也会被读到，此时为 `false`）。
    pub playing: bool,
    /// 进度 0–1；时长未知为 `None`（上层不画进度条，而不是画假进度）。
    pub progress: Option<f32>,
    /// 已播放秒数。
    pub position: f64,
    /// 总时长秒数，未知为 0。
    pub duration: f64,
    /// 数据链路。
    pub source: Source,
}

impl Track {
    /// 一行副标题：歌手 + 兜底链路的说明（取不到就空）。
    pub fn subtitle(&self) -> String {
        match self.source {
            Source::SystemMedia => self.artist.trim().to_string(),
            Source::AudioSession => "正在播放（来源仅进程名）".to_string(),
        }
    }

    /// 有没有可画的封面。
    pub fn artwork(&self) -> Option<&[u8]> {
        self.artwork_rgba.as_deref()
    }
}

/// 媒体传输指令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    TogglePlayPause,
    Next,
    Previous,
}

/// 让调用线程具备 WinRT 所需的 MTA 环境；离开作用域自动减计数。
struct Apartment(windows::Win32::System::Com::CO_MTA_USAGE_COOKIE);

impl Apartment {
    fn acquire() -> Option<Self> {
        let cookie = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() }.ok()?;
        Some(Self(cookie))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Com::CoDecrementMTAUsage(self.0);
        }
    }
}

/// 有界等待：等到 `Completed` 取结果，超时 / 出错返回 `None`。
fn wait<T: windows::core::RuntimeType + Clone>(op: IAsyncOperation<T>) -> Option<T> {
    let deadline = Instant::now() + Duration::from_millis(400);
    loop {
        match op.Status().ok()? {
            AsyncStatus::Completed => return op.GetResults().ok(),
            AsyncStatus::Started => {
                if Instant::now() >= deadline {
                    let _ = op.Cancel();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => return None,
        }
    }
}

fn manager() -> Option<Manager> {
    wait(Manager::RequestAsync().ok()?)
}

fn current_session() -> Option<Session> {
    manager()?.GetCurrentSession().ok()
}

fn text(value: windows::core::Result<HSTRING>) -> String {
    value.map(|h| h.to_string()).unwrap_or_default()
}

/// 读一次「正在播放」。没有任何正在播的东西就返回 `None`。
///
/// 顺序：GSMTC → 音频会话兜底。两条都空 → `None`（上层隐藏媒体位）。
pub fn now_playing() -> Option<Track> {
    let _apartment = Apartment::acquire()?;
    system_media().or_else(audio_session)
}

/// GSMTC 链路：元数据齐全的那条。
fn system_media() -> Option<Track> {
    let session = current_session()?;
    let props = wait(session.TryGetMediaPropertiesAsync().ok()?)?;
    let title = text(props.Title());
    if title.trim().is_empty() {
        return None;
    }
    let playing = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .map(|s| s == Status::Playing)
        .unwrap_or(false);

    let (position, duration) = match session.GetTimelineProperties() {
        Ok(t) => {
            let pos = t
                .Position()
                .map(|d| d.Duration as f64 / 10_000_000.0)
                .unwrap_or(0.0);
            let end = t
                .EndTime()
                .map(|d| d.Duration as f64 / 10_000_000.0)
                .unwrap_or(0.0);
            let start = t
                .StartTime()
                .map(|d| d.Duration as f64 / 10_000_000.0)
                .unwrap_or(0.0);
            (pos - start, end - start)
        }
        Err(_) => (0.0, 0.0),
    };

    let progress = if duration > 0.5 {
        Some((position.max(0.0) / duration).clamp(0.0, 1.0) as f32)
    } else {
        None
    };

    Some(Track {
        title,
        artist: text(props.Artist()),
        app_id: text(session.SourceAppUserModelId()),
        artwork_rgba: artwork(&props),
        playing,
        progress,
        position: position.max(0.0),
        duration: duration.max(0.0),
        source: Source::SystemMedia,
    })
}

/// 封面：走缩略图流 → 内存 → WIC 缩放并转成 56×56 BGRA 预乘。
fn artwork(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Vec<u8>> {
    let thumb: IRandomAccessStreamReference = props.Thumbnail().ok()?;
    let stream = wait(thumb.OpenReadAsync().ok()?)?;
    // 只缩略图，不需要原图质量；超过 8 MiB 的图直接放弃（封面不该这么大）。
    let size = stream.Size().ok()?;
    if size == 0 || size > 8 * 1024 * 1024 {
        return None;
    }
    let size = size as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let loaded = wait(reader.LoadAsync(size).ok()?)?;
    let mut raw = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut raw).ok()?;
    // 关掉 reader（释放流），失败无所谓。
    let _ = reader.Close();
    decode_to_artwork(&mut raw)
}

/// WIC：任意格式（JPEG/PNG/WebP with HEIF ext…）→ 56×56 BGRA 预乘。
fn decode_to_artwork(raw: &mut [u8]) -> Option<Vec<u8>> {
    if raw.is_empty() {
        return None;
    }
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let memory: IWICStream = factory.CreateStream().ok()?;
        memory.InitializeFromMemory(raw).ok()?;
        let stream: IStream = memory.cast().ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame: IWICBitmapSource = decoder.GetFrame(0).ok()?.cast().ok()?;

        let scaler = factory.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(
                &frame,
                ARTWORK_PX as u32,
                ARTWORK_PX as u32,
                WICBitmapInterpolationModeFant,
            )
            .ok()?;
        let scaled: IWICBitmapSource = scaler.cast().ok()?;

        let converter: IWICFormatConverter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaled,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let source: IWICBitmapSource = converter.cast().ok()?;

        let mut out = vec![0u8; ARTWORK_BYTES];
        source
            .CopyPixels(
                std::ptr::null(),
                (ARTWORK_PX * 4) as u32,
                out.as_mut_slice(),
            )
            .ok()?;
        Some(out)
    }
}

/// 音频会话兜底：挑一个正在出声、非系统音效的会话，用进程名当标题。
fn audio_session() -> Option<Track> {
    let (pid, name, path) = volume::active_render_app()?;
    let _ = pid;
    Some(Track {
        title: name,
        artist: String::new(),
        app_id: path,
        artwork_rgba: None,
        playing: true,
        progress: None,
        position: 0.0,
        duration: 0.0,
        source: Source::AudioSession,
    })
}

/// 发送一条传输指令。成功返回 `true`（会话接受请求）。
pub fn control(cmd: Transport) -> bool {
    let Some(_apartment) = Apartment::acquire() else {
        return false;
    };
    let Some(session) = current_session() else {
        return false;
    };
    let result = match cmd {
        Transport::TogglePlayPause => session.TryTogglePlayPauseAsync().ok().and_then(wait),
        Transport::Next => session.TrySkipNextAsync().ok().and_then(wait),
        Transport::Previous => session.TrySkipPreviousAsync().ok().and_then(wait),
    };
    result.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自测①：**真机读数**，打原始结构，供命令行验收。
    /// 跑法：`cargo test -p isle-win32 now_playing_print -- --nocapture`
    #[test]
    fn now_playing_print() {
        match now_playing() {
            Some(t) => {
                let art = match t.artwork() {
                    Some(b) => format!("artwork {}x{} ({} B)", ARTWORK_PX, ARTWORK_PX, b.len()),
                    None => "artwork None".to_string(),
                };
                println!(
                    "now_playing() = Track{{ title:{:?}, artist:{:?}, app_id:{:?}, {} , playing:{}, progress:{:?}, source:{} }}",
                    t.title,
                    t.artist,
                    t.app_id,
                    art,
                    t.playing,
                    t.progress,
                    t.source.label()
                );
            }
            None => println!("now_playing() = None（无媒体，未编造数据）"),
        }
    }

    /// 自测②：封面若存在，必须是 56×56 BGRA 且预乘（r,g,b ≤ a）。
    #[test]
    fn artwork_is_premultiplied_56() {
        let Some(t) = now_playing() else {
            println!("跳过：无媒体");
            return;
        };
        let Some(bytes) = t.artwork() else {
            println!("跳过：本条没有封面");
            return;
        };
        assert_eq!(bytes.len(), ARTWORK_BYTES);
        let bad = bytes
            .chunks_exact(4)
            .filter(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3])
            .count();
        assert_eq!(bad, 0, "有 {bad} 个像素不是预乘的");
        println!("封面 {ARTWORK_PX}×{ARTWORK_PX} BGRA 预乘，全部像素合法");
    }

    /// 自测③：解码器本身能工作——1×1 PNG → 56×56 输出。
    #[test]
    fn decoder_scales_to_56() {
        // 1×1 纯红 PNG（120 B，GDI+ 生成，不引入测试依赖）。
        const PNG: [u8; 120] = [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x01, 0x73, 0x52, 0x47, 0x42, 0x00,
            0xAE, 0xCE, 0x1C, 0xE9, 0x00, 0x00, 0x00, 0x04, 0x67, 0x41, 0x4D, 0x41, 0x00, 0x00,
            0xB1, 0x8F, 0x0B, 0xFC, 0x61, 0x05, 0x00, 0x00, 0x00, 0x09, 0x70, 0x48, 0x59, 0x73,
            0x00, 0x00, 0x0E, 0xC3, 0x00, 0x00, 0x0E, 0xC3, 0x01, 0xC7, 0x6F, 0xA8, 0x64, 0x00,
            0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x18, 0x57, 0x63, 0xB8, 0x23, 0x27, 0xF7,
            0x1F, 0x00, 0x05, 0x0A, 0x02, 0x18, 0xB0, 0x82, 0x5D, 0x3A, 0x00, 0x00, 0x00, 0x00,
            0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let mut raw = PNG.to_vec();
        let out = decode_to_artwork(&mut raw).expect("WIC 应该能解这张 PNG");
        assert_eq!(out.len(), ARTWORK_BYTES);
        let a = out[3];
        assert!(a > 0, "红色不透明点的 alpha 不该是 0");
        println!(
            "PNG 1×1 → {}×{} BGRA 预乘成功，首像素 BGRA={:?}",
            ARTWORK_PX,
            ARTWORK_PX,
            &out[0..4]
        );
    }
}
