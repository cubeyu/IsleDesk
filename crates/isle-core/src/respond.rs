//! 谁来回话：内核侧的 [`Responder`] 实现。
//!
//! [`serve`](crate::ipc_driver::serve) 把解出来的请求交给一个 `Responder`，但一直到
//! 现在，这个位置上只有测试里现写的闭包——**真跑起来的内核没有人回话**。这一层补的
//! 就是那个人：五类请求各自怎么答、答不出时给什么码。
//!
//! ## 四条定死
//!
//! 1. **错误码是稳定契约**，窄到五个。日志、文案、设置台的分支都按它走，所以这里
//!    只能加，不能改数值，更不能把一个码复用给第二种意思：
//!    `1` 热键串不合法（含系统保留键）、`2` 键已被别的动作占着、
//!    `3` 配置 blob 不是合法 TOML、`4` 请求体解不出（kind 未登记 / 截断 / 尾部多余）、
//!    `5` 配置存不进盘（没有写权限、目录被占、磁盘满）。
//! 2. **释放热键幂等**。`KeybindRelease` 一个没申请的动作也回成功：设置台等 2 s 超时
//!    后会重发，把「重发」判成错会让它分不清「内核没收到」和「内核收到了但你记错账」。
//!    真正需要看见的是「占着这个键的是别人」，那条由申请侧用码 `2` 报。
//! 3. **应答入队失败要记账**。`queue_frame` 在出站队列到 4 MiB 时会拒（背压），这时
//!    客户端只会等到超时；把拒绝次数算进 `Health` 里，才不会出现「客户端说超时、内核
//!    说一切正常」这种两边都对不上的场面。
//! 4. **坏配置不推翻旧配置**。一次打错的保存只回一个码，`config_rev` 不动、手上那份
//!    原样留着——把桌面清空不是「保守失败」。
//!
//! ## 这一层没做的
//!
//! - **不发事件**。`Appearance` / `Health` / `Seat` / `Ledger` 四类事件要有真触发源
//!   （外观 token 换版、表面降级、席位裁决、台账恢复），现在一个都还没接；凭空定时
//!   推一条只能制造假信号。
//! - **不管鉴权**。谁能连上谁就能改配置，SID / 完整性级别校验（§5.6.5）在管道侧，
//!   两套后端都还是 `TODO(待验证)`。
//! - **配置落盘只在给了路径时**。`with_store(path)` 之后 `ApplyConfig` 会先 `store`
//!   再记账（写不下去回码 `5`、旧配置原样留着）；不给路径（单测、纯逻辑调用）仍旧
//!   只留内存。落盘走 [`crate::config::store`] 的四条契约（先自检、没变不碰盘、先备份、
//!   原子替换），这一层不重复实现，也不 fsync。
//! - **热键账本不落盘**。`KeybindClaim` 记的是"现在这一进程占着哪个键"，和配置文件里的
//!   `[hotkeys]` 段是两件事：前者是运行期账，后者由设置台写成配置再经 `ApplyConfig` 进来。
//!   把账本也写进配置会让"申请失败"变成"改文件"，这一批不动。
//! - 真管道上的往返没跑过（第五十二批的 `PipeTransport` 还没上 CI）；这里全是内存里
//!   的字节，Linux 上可测。

use std::collections::BTreeMap;
use std::path::PathBuf;

use isle_ipc::payload::{Error as PayloadError, Request, Response};
use isle_ipc::Envelope;

use crate::components::{Components, Surface};
use crate::config::{Config, ConfigError};
use crate::hotkey::{HotkeyError, HotkeySpec};
use crate::ipc_driver::Responder;
use crate::ipc_host::Host;

/// 热键串解不出（含系统保留组合）。
pub const ERR_BAD_CHORD: u16 = 1;
/// 这个键已经被别的动作占着。
pub const ERR_CHORD_TAKEN: u16 = 2;
/// 配置 blob 不是合法 TOML（或不是合法 UTF-8）。
pub const ERR_BAD_CONFIG: u16 = 3;
/// 请求体解不出：kind 未登记、字段截断、尾部多余字节。
pub const ERR_UNKNOWN_REQUEST: u16 = 4;
/// 配置存不进盘：没写权限、目录被独占、磁盘满。配置本身是合法的，只是没留住。
pub const ERR_CONFIG_STORE: u16 = 5;

/// `Seats` 答复体的布局版本。
pub const SEATS_LAYOUT: u8 = 1;
/// `Health` 答复体的布局版本。
pub const HEALTH_LAYOUT: u8 = 1;

/// `Health` 答复体里八个计数占的字节数（每个 `u32`）。
const HEALTH_FIELDS: usize = 8;

/// 内核侧应答者：握住配置、热键账本与五表面开关。
///
/// 状态全在内存；`Responder::respond` 拿到的 `&mut Host` 只用来读计数与入队。
#[derive(Debug, Default)]
pub struct KernelResponder {
    components: Components,
    /// 落盘目标；`None` 时 `ApplyConfig` 只改内存（单测与纯逻辑调用走这条）。
    store_path: Option<PathBuf>,
    config: Option<Config>,
    config_rev: u32,
    issues: usize,
    keybinds: BTreeMap<String, HotkeySpec>,
    refused: u64,
    answered: u64,
}

impl KernelResponder {
    /// 五表面全开（与 `Components::all_enabled()` 同义）。
    pub fn new() -> Self {
        Self {
            components: Components::all_enabled(),
            ..Self::default()
        }
    }

    /// 按给定的表面开关建。
    pub fn with_components(components: Components) -> Self {
        Self {
            components,
            ..Self::default()
        }
    }

    /// 让 `ApplyConfig` 落盘到这个路径。不给就是只改内存。
    ///
    /// 落盘失败**不算收下**：回码 `5`、`config_rev` 不加、手上那份旧配置原样留着。
    /// 反过来（内存收下、盘上没写）会让设置台以为存住了，重启即丢。
    pub fn with_store(mut self, path: impl Into<PathBuf>) -> Self {
        self.store_path = Some(path.into());
        self
    }

    /// 落盘目标。日志与测试要看它现在往哪儿写。
    pub fn store_path(&self) -> Option<&PathBuf> {
        self.store_path.as_ref()
    }

    /// 最近一次 `ApplyConfig` 收下的配置；一次都没成功过时是 `None`。
    pub fn config(&self) -> Option<&Config> {
        self.config.as_ref()
    }

    /// 现在握着的那份表面开关。
    ///
    /// 单独给一个读口，是因为"运行期改了开关"要能被外部比对：内核落实完之后把新的灌
    /// 进来（[`crate::respond_live::LiveResponder`]），它得先能读到旧的才谈得上"变没变"。
    pub fn components(&self) -> Components {
        self.components
    }

    /// 换掉表面开关。只换开关，配置与热键账本一概不碰。
    pub fn set_components(&mut self, components: Components) {
        self.components = components;
    }

    /// 配置版本：每成功收下一次 `ApplyConfig` 加一，失败的加零。
    pub fn config_rev(&self) -> u32 {
        self.config_rev
    }

    /// 最近一次 `ApplyConfig` 里带了几条待修项（`Config::parse` 的第二个返回值）。
    pub fn issues(&self) -> usize {
        self.issues
    }

    /// 当前占着某个键的动作。比较用 [`HotkeySpec::canonical`]，所以 `ctrl+q` 与
    /// `Ctrl+Q` 算同一个键。
    pub fn holder_of(&self, chord: &HotkeySpec) -> Option<&str> {
        let want = chord.canonical();
        self.keybinds
            .iter()
            .find(|(_, held)| held.canonical() == want)
            .map(|(action, _)| action.as_str())
    }

    /// 某个动作当前申请的键。
    pub fn chord_of(&self, action: &str) -> Option<HotkeySpec> {
        self.keybinds.get(action).copied()
    }

    /// 已经答复过几条请求（含答错的）。
    pub fn answered(&self) -> u64 {
        self.answered
    }

    /// 因为出站队列已满而没能入队的应答条数。
    pub fn refused(&self) -> u64 {
        self.refused
    }

    /// 一条请求的答复。**不入队**——入队是 [`Responder::respond`] 的事。
    ///
    /// 拆出来是为了让语义能在没有队列的情况下被测：队列本身只负责字节搬运，答得对不对
    /// 跟队列满没满没关系。
    pub fn reply_to(&mut self, req: &Envelope, host: &Host) -> Response {
        self.answered = self.answered.wrapping_add(1);
        match Request::decode(&req.payload) {
            Ok(Request::Health) => Response::Ok(self.health_body(host)),
            Ok(Request::Seats) => Response::Ok(self.seats_body()),
            Ok(Request::ApplyConfig(blob)) => self.apply(&blob),
            Ok(Request::KeybindClaim { action, chord }) => self.claim(&action, &chord),
            // 幂等，见模块文档第 2 条。
            Ok(Request::KeybindRelease { action }) => {
                self.keybinds.remove(&action);
                Response::Ok(Vec::new())
            }
            Err(e) => err(ERR_UNKNOWN_REQUEST, bad_request_message(&e)),
        }
    }

    /// `Seats` 的答复体：五表面全列，`enabled` / `implemented` 各一字节。
    ///
    /// 布局：`[layout u8][count u8]([index u8][enabled u8][implemented u8])*`。
    /// 禁用的表面也列出来——设置台要画「有这块，但关着」，不列它就没法区分
    /// 「关着」与「这个版本没有」。
    pub fn seats_body(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + Surface::ALL.len() * 3);
        out.push(SEATS_LAYOUT);
        out.push(Surface::ALL.len() as u8);
        for (i, s) in Surface::ALL.iter().enumerate() {
            out.push(i as u8);
            out.push(u8::from(self.components.enabled(*s)));
            out.push(u8::from(s.implemented()));
        }
        out
    }

    /// `Health` 的答复体。
    ///
    /// 布局：`[layout u8]` + 八个 `u32`（小端）：
    /// `config_rev` / `keybinds` / `issues` / `refused` /
    /// `sessions` / `frames` / `dropped` / `failures`。
    pub fn health_body(&self, host: &Host) -> Vec<u8> {
        let mut out = Vec::with_capacity(1 + HEALTH_FIELDS * 4);
        out.push(HEALTH_LAYOUT);
        for v in [
            self.config_rev,
            saturate(self.keybinds.len() as u64),
            saturate(self.issues as u64),
            saturate(self.refused),
            saturate(host.sessions()),
            saturate(host.frames()),
            saturate(host.dropped()),
            host.failures(),
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    fn apply(&mut self, blob: &[u8]) -> Response {
        let text = match std::str::from_utf8(blob) {
            Ok(t) => t,
            Err(e) => return err(ERR_BAD_CONFIG, format!("配置不是 UTF-8：{e}")),
        };
        match Config::parse(text) {
            Ok((config, issues)) => {
                if let Some(path) = &self.store_path {
                    // 先落盘再记账：写不下去就是没存住，不能回一个成功让设置台以为存了。
                    if let Err(e) = crate::config::store(path, &config) {
                        return err(ERR_CONFIG_STORE, format!("配置存不下去：{e}"));
                    }
                }
                self.config = Some(config);
                self.config_rev = self.config_rev.wrapping_add(1);
                self.issues = issues.len();
                Response::Ok(Vec::new())
            }
            // 失败时旧配置原样留着，见模块文档第 4 条。
            Err(e) => err(ERR_BAD_CONFIG, bad_config_message(&e)),
        }
    }

    fn claim(&mut self, action: &str, chord: &str) -> Response {
        let spec = match HotkeySpec::parse(chord) {
            Ok(s) => s,
            Err(e) => return err(ERR_BAD_CHORD, bad_chord_message(&e)),
        };
        if let Some(holder) = self.holder_of(&spec) {
            if holder != action {
                return err(
                    ERR_CHORD_TAKEN,
                    format!("{} 已被 {holder} 占着", spec.canonical()),
                );
            }
        }
        // 同一动作换键：新键占上，旧键随之释放（`BTreeMap` 是动作 → 键，插入即覆盖）。
        self.keybinds.insert(action.to_owned(), spec);
        Response::Ok(Vec::new())
    }
}

impl Responder for KernelResponder {
    fn respond(&mut self, req: &Envelope, host: &mut Host) {
        let reply = self.reply_to(req, host);
        let frame = Envelope::response(req.seq, reply.encode()).encode();
        if host.queue_frame(&frame).is_err() {
            self.refused = self.refused.wrapping_add(1);
        }
    }
}

fn saturate(v: u64) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

fn err(code: u16, message: String) -> Response {
    Response::Err { code, message }
}

/// 错误文案给人看，`code` 给程序看；文案只带原始原因，不重写语义。
fn bad_config_message(e: &ConfigError) -> String {
    format!("配置解析失败：{e}")
}

fn bad_chord_message(e: &HotkeyError) -> String {
    format!("热键不合法：{e}")
}

fn bad_request_message(e: &PayloadError) -> String {
    format!("请求体解不出：{e}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_ipc::payload::{REQ_HEALTH, REQ_SEATS};

    use crate::ipc_host::Action;
    use isle_ipc::Decoder;

    /// 只问不排队：语义测试都走这条，免得被队列状态搅进来。
    fn ask(r: &mut KernelResponder, seq: u32, payload: &[u8]) -> Response {
        let h = Host::new();
        r.reply_to(&Envelope::request(seq, payload.to_vec()), &h)
    }

    fn ok_body(reply: Response) -> Vec<u8> {
        match reply {
            Response::Ok(b) => b,
            other => panic!("本该成功：{other:?}"),
        }
    }

    fn err_code(reply: Response) -> (u16, String) {
        match reply {
            Response::Err { code, message } => (code, message),
            other => panic!("本该失败：{other:?}"),
        }
    }

    fn u32_at(body: &[u8], index: usize) -> u32 {
        let at = 1 + index * 4;
        u32::from_le_bytes(body[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn 健康答复的布局与版本() {
        let mut r = KernelResponder::new();
        let body = ok_body(ask(&mut r, 1, &[REQ_HEALTH]));
        assert_eq!(body.len(), 1 + HEALTH_FIELDS * 4);
        assert_eq!(body[0], HEALTH_LAYOUT);
        assert_eq!(u32_at(&body, 0), 0, "还没收过配置");
        assert_eq!(u32_at(&body, 1), 0, "还没申请热键");
        assert_eq!(u32_at(&body, 3), 0, "一条都没被拒");
    }

    #[test]
    fn 席位答复把五块全列出来() {
        let mut r = KernelResponder::new();
        let body = ok_body(ask(&mut r, 7, &[REQ_SEATS]));
        assert_eq!(body[0], SEATS_LAYOUT);
        assert_eq!(body[1], 5);
        assert_eq!(body.len(), 2 + 5 * 3);
        assert_eq!(
            &body[2 + 4 * 3..2 + 5 * 3],
            [4, 1, 0],
            "widgets 开着但没实现"
        );
    }

    #[test]
    fn 关掉的表面在席位里是关着不是不存在() {
        let mut c = Components::all_enabled();
        c.bar.enabled = false;
        let mut r = KernelResponder::with_components(c);
        let body = ok_body(ask(&mut r, 2, &[REQ_SEATS]));
        assert_eq!(&body[2..5], [0, 0, 1], "bar 关着，但仍在表里");
        assert_eq!(body[1], 5, "行数不因为关掉而少");
    }

    #[test]
    fn 合法配置收下并推版本() {
        let mut r = KernelResponder::new();
        let toml = Config::default().to_toml().unwrap();
        let body = ok_body(ask(
            &mut r,
            3,
            &Request::ApplyConfig(toml.into_bytes()).encode(),
        ));
        assert!(body.is_empty(), "ApplyConfig 成功不带 body");
        assert_eq!(r.config_rev(), 1);
        assert!(r.config().is_some());
    }

    #[test]
    fn 坏配置报码3且旧配置不动() {
        let mut r = KernelResponder::new();
        let good = Config::default().to_toml().unwrap();
        ask(&mut r, 4, &Request::ApplyConfig(good.into_bytes()).encode());
        let (code, message) = err_code(ask(
            &mut r,
            5,
            &Request::ApplyConfig(b"[[[".to_vec()).encode(),
        ));
        assert_eq!(code, ERR_BAD_CONFIG);
        assert!(message.contains("配置"), "文案要带原因：{message}");
        assert_eq!(r.config_rev(), 1, "失败的保存不该推版本");
        assert!(r.config().is_some(), "旧配置该原样留着");
    }

    #[test]
    fn 非utf8的配置也算坏配置() {
        let mut r = KernelResponder::new();
        let (code, _) = err_code(ask(
            &mut r,
            6,
            &Request::ApplyConfig(vec![0xff, 0xfe]).encode(),
        ));
        assert_eq!(code, ERR_BAD_CONFIG);
    }

    /// 每例一个独立目录：同名测试并行跑也不会互相踩（pid + tag）。
    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("isle-respond-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }

        fn config(&self) -> PathBuf {
            self.0.join("config.toml")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 改一处非默认值，保证"存进去的"和"默认值"能区分开。
    fn non_default() -> Config {
        let mut cfg = Config::default();
        cfg.theme.apply_system = false; // 默认是 true，改它才和默认值区分得开
        cfg
    }

    #[test]
    fn 落盘的配置下次启动读得回来() {
        let d = Dir::new("store");
        let path = d.config();
        let mut r = KernelResponder::new().with_store(&path);
        let cfg = non_default();
        let toml = cfg.to_toml().unwrap();
        let body = ok_body(ask(
            &mut r,
            20,
            &Request::ApplyConfig(toml.into_bytes()).encode(),
        ));
        assert!(body.is_empty(), "ApplyConfig 成功不带 body");
        assert_eq!(r.config_rev(), 1);

        // 关键一步：不是问应答者记没记住，是真从盘上读回来。
        let back = crate::config::load(&path);
        assert_eq!(back.config, cfg, "盘上的值与收下的那份必须一致");
    }

    #[test]
    fn 存不进盘回码5且旧配置不动() {
        let d = Dir::new("nostore");
        // 目标指向一个目录：`read_to_string` 直接失败，写也写不进去。
        let mut r = KernelResponder::new().with_store(&d.0);
        let (code, message) = err_code(ask(
            &mut r,
            21,
            &Request::ApplyConfig(Config::default().to_toml().unwrap().into_bytes()).encode(),
        ));
        assert_eq!(code, ERR_CONFIG_STORE);
        assert!(message.contains("存不下去"), "文案要带原因：{message}");
        assert_eq!(r.config_rev(), 0, "没存住就不该推版本");
        assert!(r.config().is_none(), "不该把一份没落盘的配置说成收下了");
    }

    #[test]
    fn 同一份配置再存一次不碰盘() {
        let d = Dir::new("again");
        let path = d.config();
        let mut r = KernelResponder::new().with_store(&path);
        let toml = Config::default().to_toml().unwrap();
        for seq in [22, 23] {
            ok_body(ask(
                &mut r,
                seq,
                &Request::ApplyConfig(toml.clone().into_bytes()).encode(),
            ));
        }
        assert_eq!(r.config_rev(), 2, "两次都算收下");
        // 第二次 `store` 走 `Unchanged`：不产生 `.bak-*`，目录里只有那一份配置。
        let names: Vec<String> = std::fs::read_dir(&d.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["config.toml".to_string()], "多出来的是备份");
    }

    #[test]
    fn 不给落盘路径时仍是只改内存() {
        let mut r = KernelResponder::new();
        ok_body(ask(
            &mut r,
            24,
            &Request::ApplyConfig(Config::default().to_toml().unwrap().into_bytes()).encode(),
        ));
        assert!(r.store_path().is_none());
        assert_eq!(r.config_rev(), 1);
    }

    #[test]
    fn 热键申请成功后能查到() {
        let mut r = KernelResponder::new();
        let req = Request::KeybindClaim {
            action: "island.toggle".into(),
            chord: "ctrl+shift+i".into(),
        };
        assert!(ok_body(ask(&mut r, 8, &req.encode())).is_empty());
        let spec = r.chord_of("island.toggle").expect("该记下来");
        assert_eq!(spec.canonical(), "Ctrl+Shift+I");
    }

    #[test]
    fn 同一个键被别的动作占着报码2() {
        let mut r = KernelResponder::new();
        let claim = |action: &str| Request::KeybindClaim {
            action: action.into(),
            chord: "Ctrl+Shift+I".into(),
        };
        ok_body(ask(&mut r, 9, &claim("island.toggle").encode()));
        let (code, message) = err_code(ask(&mut r, 10, &claim("dock.show").encode()));
        assert_eq!(code, ERR_CHORD_TAKEN);
        assert!(
            message.contains("island.toggle"),
            "要指出是谁占着：{message}"
        );
        assert!(r.chord_of("dock.show").is_none());
    }

    #[test]
    fn 同一动作换键旧键随即释放() {
        let mut r = KernelResponder::new();
        for (seq, chord) in [(11, "Ctrl+Shift+I"), (12, "Ctrl+Alt+K")] {
            let req = Request::KeybindClaim {
                action: "island.toggle".into(),
                chord: chord.into(),
            };
            ok_body(ask(&mut r, seq, &req.encode()));
        }
        assert_eq!(
            r.chord_of("island.toggle").unwrap().canonical(),
            "Ctrl+Alt+K"
        );
        let old = HotkeySpec::parse("Ctrl+Shift+I").unwrap();
        assert!(r.holder_of(&old).is_none(), "旧键该空出来");
    }

    #[test]
    fn 保留键申请报码1() {
        let mut r = KernelResponder::new();
        let req = Request::KeybindClaim {
            action: "island.toggle".into(),
            chord: "Win+E".into(),
        };
        let (code, _) = err_code(ask(&mut r, 13, &req.encode()));
        assert_eq!(code, ERR_BAD_CHORD);
        assert!(r.chord_of("island.toggle").is_none());
    }

    #[test]
    fn 没有修饰键的热键报码1() {
        let mut r = KernelResponder::new();
        let req = Request::KeybindClaim {
            action: "island.toggle".into(),
            chord: "I".into(),
        };
        let (code, _) = err_code(ask(&mut r, 14, &req.encode()));
        assert_eq!(code, ERR_BAD_CHORD);
    }

    #[test]
    fn 释放热键幂等() {
        let mut r = KernelResponder::new();
        let claim = Request::KeybindClaim {
            action: "dock.show".into(),
            chord: "Ctrl+Alt+D".into(),
        };
        ok_body(ask(&mut r, 15, &claim.encode()));
        let release = Request::KeybindRelease {
            action: "dock.show".into(),
        };
        for seq in [16, 17] {
            ok_body(ask(&mut r, seq, &release.encode()));
        }
        assert!(r.chord_of("dock.show").is_none());
    }

    #[test]
    fn 认不得的请求体报码4且不崩() {
        let mut r = KernelResponder::new();
        for (seq, payload) in [(18, vec![0x7f]), (19, vec![]), (20, vec![REQ_HEALTH, 0x00])] {
            let (code, _) = err_code(ask(&mut r, seq, &payload));
            assert_eq!(code, ERR_UNKNOWN_REQUEST, "{payload:?}");
        }
        assert_eq!(r.answered(), 3, "答错的也算答过");
    }

    // ---- 入队那一半：只有这几条碰 Host ----

    /// 推到「服务中」，队列才会有 arm 动作、`next_chunk` 才借得出字节。
    fn serving_host() -> Host {
        let mut h = Host::new();
        assert!(
            matches!(h.next_action(), Action::Create),
            "第一步该是建管道"
        );
        h.on_created();
        assert!(matches!(h.next_action(), Action::Connect));
        // ERROR_PIPE_CONNECTED：客户端早就在那儿了，accept 当场成功，直接进服务态。
        h.on_connect(535);
        assert!(h.has_session(), "连上就该开始一段会话");
        assert!(
            matches!(h.next_action(), Action::IssueRead),
            "服务态的头一步是挂读"
        );
        h
    }

    #[test]
    fn 应答回带请求的号并入队一帧() {
        let mut r = KernelResponder::new();
        let mut h = serving_host();
        r.respond(&Envelope::request(41, vec![REQ_HEALTH]), &mut h);
        // 信封 14 + payload + crc 4；payload = 响应 kind 1 + blob 长度 4 + 正文。
        let body = 1 + HEALTH_FIELDS * 4;
        assert_eq!(h.pending_out(), 14 + (1 + 4 + body) + 4);
        let mut d = Decoder::new();
        d.push(h.next_chunk());
        let (env, _) = d.next_frame_with_len().unwrap().expect("解不出一帧");
        assert_eq!(env.seq, 41);
        assert_eq!(env.kind, isle_ipc::Kind::Response);
        assert!(matches!(
            Response::decode(&env.payload),
            Ok(Response::Ok(_))
        ));
    }

    #[test]
    fn 每问一句只入队一帧() {
        let mut r = KernelResponder::new();
        let mut h = Host::new();
        r.respond(&Envelope::request(51, vec![REQ_SEATS]), &mut h);
        let one = h.pending_out();
        r.respond(&Envelope::request(52, vec![REQ_SEATS]), &mut h);
        assert_eq!(h.pending_out(), one * 2, "一问一答，不多发");
        assert_eq!(r.answered(), 2);
    }

    #[test]
    fn 出站队列满了拒掉的应答要记账() {
        let mut r = KernelResponder::new();
        let mut h = Host::new();
        // 4 MiB 上限，塞到塞不进为止。
        let chunk = vec![0u8; 1 << 20];
        let mut queued = 0;
        while h.queue_frame(&chunk).is_ok() {
            queued += 1;
            assert!(queued <= 8, "队列上限没生效");
        }
        r.respond(&Envelope::request(61, vec![REQ_HEALTH]), &mut h);
        assert_eq!(r.refused(), 1, "被拒的应答必须记一笔");
        let body = ok_body(r.reply_to(&Envelope::request(62, vec![REQ_HEALTH]), &h));
        assert_eq!(u32_at(&body, 3), 1, "Health 里要看得见");
    }
}
