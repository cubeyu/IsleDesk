//! 系统媒体会话（SMTC）：读「正在播放」与发送播放控制。
//!
//! 只在 Windows 上编译（crate 根有 `#![cfg(windows)]`）。约定：
//! - 任何一步失败都返回 `None` / `false`，不 panic、不重试——媒体源不可用时
//!   岛的媒体位直接隐藏（§6.3.5 失败降级），不做每帧探测。
//! - 调用会阻塞（`IAsyncOperation::get`），只允许在后台线程调用；UI 线程不要直接调。
//! - 例外是 [`control`]：它**不返回 `bool`**，而是 [`TransportOutcome`]（接受 / 拒绝 /
//!   HRESULT 失败 / 未完成 / 没有会话）。验收 B 要的是「会话收没收」，`bool` 答不了这个。

use std::time::{Duration, Instant};

use isle_core::media::{transport_outcome, TransportOutcome, CONTROL_WAIT_MS};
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
    /// 失败时把 `CoIncrementMTAUsage` 的 HRESULT 原样带回去（不要 `Option`，那会把码吞掉）。
    fn acquire() -> Result<Self, i32> {
        match unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() } {
            Ok(cookie) => Ok(Self(cookie)),
            Err(e) => Err(hr_of(&e)),
        }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Com::CoDecrementMTAUsage(self.0);
        }
    }
}

/// 有界等待的三态：等到 / 期限到 / 失败（带原始 HRESULT）。
///
/// 读数据那条路（`wait`）只需要「有没有值」，控制那条路（`control`）必须分清
/// 「没等到」和「失败」—— 这两者在验收日志里是完全不同的两句话。
enum Waited<T> {
    Done(T),
    /// 期限到了还没 `Completed`（已 `Cancel`）
    Timeout,
    /// 异步以失败收尾，或状态读不出来：带原始 HRESULT
    Failed(i32),
}

/// `windows_core::Error` → 原始 HRESULT（`.code().0` 是 i32，负数即失败码）。
fn hr_of(e: &windows::core::Error) -> i32 {
    e.code().0
}

/// 有界等待，保留失败码：轮询 5 ms，到 `CONTROL_WAIT_MS` 就取消并报 `Timeout`。
///
/// 不用 `windows-future` 的阻塞 `join`，免得为一次调用多引一个直接依赖。
fn wait_strict<T: windows::core::RuntimeType + Clone>(op: &IAsyncOperation<T>) -> Waited<T> {
    let deadline = Instant::now() + Duration::from_millis(CONTROL_WAIT_MS);
    loop {
        match op.Status() {
            Ok(AsyncStatus::Completed) => {
                return match op.GetResults() {
                    Ok(v) => Waited::Done(v),
                    Err(e) => Waited::Failed(hr_of(&e)),
                }
            }
            Ok(AsyncStatus::Started) => {
                if Instant::now() >= deadline {
                    let _ = op.Cancel();
                    return Waited::Timeout;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            // Canceled / Error：`GetResults` 那边能给出 HRESULT 就拿出来；给不出就当没等到。
            Ok(_) => {
                return match op.GetResults() {
                    Ok(_) => Waited::Timeout,
                    Err(e) => Waited::Failed(hr_of(&e)),
                }
            }
            Err(e) => return Waited::Failed(hr_of(&e)),
        }
    }
}

/// 有界等待（读数据用）：等到 `Completed` 取结果，超时 / 出错返回 `None`。
fn wait<T: windows::core::RuntimeType + Clone>(op: IAsyncOperation<T>) -> Option<T> {
    match wait_strict(&op) {
        Waited::Done(v) => Some(v),
        _ => None,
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
    let _apartment = Apartment::acquire().ok()?;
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

/// 发一条传输指令，并把「会话到底收没收到」**带证据**返回。
///
/// 四段分开报，每段失败都带原始 HRESULT：MTA → 取 manager → 取会话 → 发指令。
/// 两条明令：**不做 fire-and-forget**（那会让「控制没控制住」永远查不清），
/// **不加备用重试**（重试只会把「播放器不收」伪装成「多试几次就好了」）。
/// 会话完成后的 `bool` 一律原样上报，只有它说 `true` 才算接受。
pub fn control(cmd: Transport) -> TransportOutcome {
    let _apartment = match Apartment::acquire() {
        Ok(a) => a,
        Err(hr) => {
            return TransportOutcome::Failed {
                stage: "CoIncrementMTAUsage",
                hr,
            }
        }
    };

    let manager_op = match Manager::RequestAsync() {
        Ok(op) => op,
        Err(e) => {
            return TransportOutcome::Failed {
                stage: "Manager.RequestAsync",
                hr: hr_of(&e),
            }
        }
    };
    let manager = match wait_strict(&manager_op) {
        Waited::Done(m) => m,
        Waited::Timeout => return TransportOutcome::Pending,
        Waited::Failed(hr) => {
            return TransportOutcome::Failed {
                stage: "Manager.RequestAsync 结果",
                hr,
            }
        }
    };

    let session = match manager.GetCurrentSession() {
        Ok(s) => s,
        // 空接口在 windows-rs 里不是负 HRESULT，而是 `Error::empty()`（`code() == 0`，
        // 见 windows-core `Type::from_abi` 对空指针的处理）。GSMTC 没有当前会话时就走这里：
        // 这不是失败，是「没有可控制的播放器」。
        Err(e) if e.code().0 == 0 => return TransportOutcome::NoSession,
        Err(e) => {
            return TransportOutcome::Failed {
                stage: "GetCurrentSession",
                hr: hr_of(&e),
            }
        }
    };

    let (stage, started) = match cmd {
        Transport::TogglePlayPause => {
            ("TryTogglePlayPauseAsync", session.TryTogglePlayPauseAsync())
        }
        Transport::Next => ("TrySkipNextAsync", session.TrySkipNextAsync()),
        Transport::Previous => ("TrySkipPreviousAsync", session.TrySkipPreviousAsync()),
    };
    let op = match started {
        Ok(op) => op,
        Err(e) => {
            return TransportOutcome::Failed {
                stage,
                hr: hr_of(&e),
            }
        }
    };
    match wait_strict(&op) {
        Waited::Done(accepted) => transport_outcome(None, false, Some(accepted)),
        Waited::Timeout => transport_outcome(None, true, None),
        Waited::Failed(hr) => transport_outcome(Some((stage, hr)), false, None),
    }
}
