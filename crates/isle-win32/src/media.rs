//! 系统媒体会话（SMTC）：读「正在播放」与发送播放控制。
//!
//! 只在 Windows 上编译（crate 根有 `#![cfg(windows)]`）。约定：
//! - 任何一步失败都返回 `None` / `false`，不 panic、不重试——媒体源不可用时
//!   岛的媒体位直接隐藏（§6.3.5 失败降级），不做每帧探测。
//! - 调用会阻塞（`IAsyncOperation::get`），只允许在后台线程调用；UI 线程不要直接调。

use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows_future::{AsyncStatus, IAsyncOperation};

/// 当前播放快照（已经过 UTF-16 → String 转换，字段可能为空串）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    /// 专辑：艺人缺失时岛的第二行会拿它顶上（见 `isle_core::media::track_view`）
    pub album: String,
    /// GSMTC `PlaybackStatus` 的**原始码**：0 Closed / 1 Opened / 2 Changing / 3 Stopped /
    /// 4 Playing / 5 Paused。这里不做解读 —— 唯一解读处是
    /// `isle_core::media::Playback::from_status`（core 侧有单测覆盖全部码）。
    pub status: i32,
    /// `status == 4` 的便利位，只给 `bins/isled` 那份老消费方留着；新代码请读 `status`。
    pub playing: bool,
    /// 播放位置（秒）
    pub position: f64,
    /// 总时长（秒），取不到为 0
    pub duration: f64,
}

impl NowPlaying {
    /// 进度 0–1；时长未知时返回 `None`（岛不画进度条，而不是画一条假进度）。
    pub fn progress(&self) -> Option<f32> {
        if self.duration <= 0.5 {
            return None;
        }
        Some((self.position / self.duration).clamp(0.0, 1.0) as f32)
    }

    /// 一行副标题：歌手 + 来源（取不到就只有一个）。
    pub fn subtitle(&self) -> String {
        self.artist.trim().to_string()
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
///
/// 不用 `windows-future` 的阻塞 `join`，免得为一次读数据多引一个直接依赖；
/// 轮询间隔 5 ms，媒体接口通常几十毫秒内完成。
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

/// 读一次当前会话。没有会话 / 没有标题都返回 `None`。
pub fn snapshot() -> Option<NowPlaying> {
    let _apartment = Apartment::acquire()?;
    let session = current_session()?;
    let props = wait(session.TryGetMediaPropertiesAsync().ok()?)?;
    let title = text(props.Title());
    if title.trim().is_empty() {
        return None;
    }
    // 读不到播放状态就当 `Closed(0)`：岛那边会退回电量 / 音量排布，不会画一个假的播放态。
    let status = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|info| info.PlaybackStatus().ok())
        .map(|s| s.0)
        .unwrap_or(0);
    let playing = status == Status::Playing.0;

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

    Some(NowPlaying {
        title,
        artist: text(props.Artist()),
        album: text(props.AlbumTitle()),
        status,
        playing,
        position: position.max(0.0),
        duration: duration.max(0.0),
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
