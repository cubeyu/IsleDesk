//! 日志轮转（`advanced.log_retention_count` 的消费者）。
//!
//! 口径按 `docs/开发文档-v1.0/07-设置台与配置模型.md` 的表：这个键是**份数**
//! （默认 5，范围 1–20），生效方式是「重启内核」。所以轮转发生在**启动时**、
//! 本次第一条日志落盘之前：上一次运行的 `isled.log` 变成 `isled.log.1`，
//! 原来的 `.1` 变成 `.2`，依此类推，超出份数的直接删掉。
//!
//! 「份数」包含当前正在写的这一份：`keep = 3` 时盘上最多
//! `isled.log` + `isled.log.1` + `isled.log.2` 三个文件。份数调小之后，
//! 盘上多出来的老文件也一并删掉——只调大时守约等于没守约。
//!
//! 运行中按大小切：文档同表那条「单日志大小上限 MB」是 `advanced.log_max_size_mb`
//! （默认 10，范围 2–50），生效方式也是「重启内核」。它的语义是**单份上限**，
//! 所以只能在下一条日志落盘前判：当前这份已经达到上限，就先轮转一次再写，
//! 让新的一行从干净的文件开始。启动时那次轮转（[`rotate`]）和这次（[`rotate_if_large`]）
//! 共用同一套份数规则，老日志编号不会跳。
//!
//! 判满用的是文件长度，不看还能塞多少字节：一行日志一百来字节，
//! 上限是 MB 级，差一行的溢出没有实际意义，换一个精确的「预测下一行长度」反而
//! 让调用方每次都要把待写内容交给轮转模块。

use std::path::{Path, PathBuf};

/// 份数下限（含当前这份）。
pub const MIN_KEEP: u32 = 1;
/// 份数上限（含当前这份）。
pub const MAX_KEEP: u32 = 20;

/// 单份上限下限（MB）。
pub const MIN_MB: u32 = 2;
/// 单份上限上限（MB）。
pub const MAX_MB: u32 = 50;

/// 一次轮转的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rotated {
    /// 生效的份数（已夹到 [`MIN_KEEP`]..=[`MAX_KEEP`]）。
    pub keep: u32,
    /// 被往后挪或删掉的老文件个数。
    pub moved: u32,
    /// 因为超出份数被删掉的老文件个数（不包含在 `moved` 里）。
    pub dropped: u32,
}

/// 第 `i` 份老日志的路径：在文件名后面加 `.i`。
pub fn numbered(path: &Path, i: u32) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(format!(".{i}"));
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(name),
        _ => PathBuf::from(name),
    }
}

fn non_empty(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

/// 把 `path` 上已有的日志按份数轮转一次。
///
/// - 当前日志不存在或是空文件：什么都不做，返回 `Ok(None)`
///   （空文件不占份数，避免一次崩溃留下的一堆 0 字节文件把老日志挤干净）。
/// - `keep` 夹到 [`MIN_KEEP`]..=[`MAX_KEEP`]。
/// - 任何一次 `rename` / `remove` 失败都直接返回错误，调用方只写一条警告、
///   不阻断启动——日志是诊断材料，不能因为它起不来。
pub fn rotate(path: &Path, keep: u32) -> std::io::Result<Option<Rotated>> {
    let keep = keep.clamp(MIN_KEEP, MAX_KEEP);
    if !non_empty(path) {
        return Ok(None);
    }

    let mut moved = 0u32;
    let mut dropped = 0u32;

    let top = keep - 1; // 保留的老日志最大编号
    if top >= 1 {
        // 先把最老的那份腾出来，再从老到新往后挪，最后把当前这份放到 .1。
        if numbered(path, top).exists() {
            std::fs::remove_file(numbered(path, top))?;
            dropped += 1;
        }
        for i in (1..top).rev() {
            let from = numbered(path, i);
            if from.exists() {
                std::fs::rename(&from, numbered(path, i + 1))?;
                moved += 1;
            }
        }
        std::fs::rename(path, numbered(path, 1))?;
        moved += 1;
    } else {
        // keep = 1：只留当前这份，上一次运行的日志直接删。
        std::fs::remove_file(path)?;
        dropped += 1;
    }

    // 份数被调小之后，盘上可能还躺着超出保留份数的老文件（比如从 5 份改成 1 份），
    // 一并清掉，否则「份数」这个承诺只在调大时成立。
    for i in keep..=MAX_KEEP {
        let stale = numbered(path, i);
        if stale.exists() {
            std::fs::remove_file(&stale)?;
            dropped += 1;
        }
    }

    Ok(Some(Rotated {
        keep,
        moved,
        dropped,
    }))
}

/// 把「单份上限 MB」换成字节数，顺带夹到 [`MIN_MB`]..=[`MAX_MB`]。
pub fn cap_bytes(mb: u32) -> u64 {
    u64::from(mb.clamp(MIN_MB, MAX_MB)) * 1024 * 1024
}

/// 当前这份日志已经达到 `cap_bytes` 就先轮转一次。
///
/// - `cap_bytes == 0`：不切（配置还没加载时的默认状态）。
/// - 文件不存在、是空文件、或还没到上限：返回 `Ok(None)`，由调用方照常追加。
/// - 到上限：走 [`rotate`] 那一套（当前这份 → `.1`，老日志往后挪，超出份数删掉）。
pub fn rotate_if_large(path: &Path, keep: u32, cap_bytes: u64) -> std::io::Result<Option<Rotated>> {
    if cap_bytes == 0 {
        return Ok(None);
    }
    let len = match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m.len(),
        _ => return Ok(None),
    };
    if len < cap_bytes {
        return Ok(None);
    }
    rotate(path, keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只在本机临时目录里建的唯一目录，测试结束自己删。
    struct TmpDir(PathBuf);

    impl TmpDir {
        fn new(tag: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "isle-logrotate-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn log(&self) -> PathBuf {
            self.0.join("isled.log")
        }

        fn write(&self, p: &Path, body: &str) {
            std::fs::write(p, body).unwrap();
        }

        fn read(&self, i: u32) -> String {
            std::fs::read_to_string(numbered(&self.log(), i)).unwrap()
        }
    }

    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn 老日志按份数往后排() {
        let d = TmpDir::new("shift");
        d.write(&d.log(), "now");
        d.write(&numbered(&d.log(), 1), "one");
        d.write(&numbered(&d.log(), 2), "two");

        let r = rotate(&d.log(), 3).unwrap().unwrap();
        assert_eq!(r.keep, 3);
        assert_eq!(r.dropped, 1, "最老的 .2 该被删");
        assert!(!d.log().exists(), "当前这份已被挪走");
        assert_eq!(d.read(1), "now");
        assert_eq!(d.read(2), "one");
        assert!(!numbered(&d.log(), 3).exists(), "keep=3 时不该出现 .3");
    }

    #[test]
    fn 保留一份时只留当前这次() {
        let d = TmpDir::new("keep1");
        d.write(&d.log(), "old");
        d.write(&numbered(&d.log(), 1), "older");

        let r = rotate(&d.log(), 1).unwrap().unwrap();
        assert_eq!(r.keep, 1);
        assert_eq!((r.moved, r.dropped), (0, 2), "当前这份和 .1 都该没");
        assert!(!d.log().exists());
        assert!(!numbered(&d.log(), 1).exists());
    }

    #[test]
    fn 份数调小之后多出来的老文件也清掉() {
        let d = TmpDir::new("shrink");
        d.write(&d.log(), "now");
        for i in 1..=5 {
            d.write(&numbered(&d.log(), i), &format!("old{i}"));
        }

        let r = rotate(&d.log(), 2).unwrap().unwrap();
        assert_eq!((r.keep, r.moved), (2, 1));
        assert_eq!(d.read(1), "now");
        assert!(!numbered(&d.log(), 2).exists(), "keep=2 只留 .1");
        assert!(!numbered(&d.log(), 5).exists(), "老的多余文件该被清");
        assert_eq!(r.dropped, 5, ".2..=.20 里的 5 个");
    }

    #[test]
    fn 没有老日志时什么都不做() {
        let d = TmpDir::new("none");
        assert_eq!(rotate(&d.log(), 5).unwrap(), None);
    }

    #[test]
    fn 空文件不算一份() {
        let d = TmpDir::new("empty");
        d.write(&d.log(), "");
        d.write(&numbered(&d.log(), 1), "one");
        assert_eq!(rotate(&d.log(), 5).unwrap(), None);
        assert!(d.log().exists(), "空文件不动");
    }

    #[test]
    fn 份数夹到一到二十() {
        let d = TmpDir::new("clamp");
        d.write(&d.log(), "x");
        assert_eq!(rotate(&d.log(), 0).unwrap().unwrap().keep, MIN_KEEP);
        d.write(&d.log(), "x");
        assert_eq!(rotate(&d.log(), 99).unwrap().unwrap().keep, MAX_KEEP);
    }

    #[test]
    fn 跑十次之后盘上不会超过份数() {
        let d = TmpDir::new("repeat");
        for i in 0..10 {
            d.write(&d.log(), &format!("run{i}"));
            rotate(&d.log(), 3).unwrap();
        }
        d.write(&d.log(), "run10");
        rotate(&d.log(), 3).unwrap();
        let mut kept: Vec<String> = Vec::new();
        for i in 1..=5 {
            if let Ok(body) = std::fs::read_to_string(numbered(&d.log(), i)) {
                kept.push(body);
            }
        }
        assert_eq!(kept, vec!["run10", "run9"], "只留最近两次 + 当前这份");
    }

    #[test]
    fn 满了就切没满就写() {
        let d = TmpDir::new("cap");
        let cap = 64;

        d.write(&d.log(), "short");
        assert_eq!(rotate_if_large(&d.log(), 5, cap).unwrap(), None, "没满不切");
        assert_eq!(std::fs::read_to_string(d.log()).unwrap(), "short");

        d.write(&d.log(), &"x".repeat(64));
        let r = rotate_if_large(&d.log(), 5, cap).unwrap().unwrap();
        assert_eq!((r.keep, r.moved), (5, 1));
        assert_eq!(d.read(1).len(), 64, "满的那份排到 .1");
        assert!(!d.log().exists(), "留给下一次从空文件开始写");
    }

    #[test]
    fn 单份上限夹到二到五十兆() {
        assert_eq!(cap_bytes(0), 2 * 1024 * 1024);
        assert_eq!(cap_bytes(1), 2 * 1024 * 1024);
        assert_eq!(cap_bytes(10), 10 * 1024 * 1024);
        assert_eq!(cap_bytes(51), 50 * 1024 * 1024);
        assert_eq!(cap_bytes(999), 50 * 1024 * 1024);
    }

    #[test]
    fn 上限为零就是不切() {
        let d = TmpDir::new("capoff");
        d.write(&d.log(), &"x".repeat(4096));
        assert_eq!(rotate_if_large(&d.log(), 5, 0).unwrap(), None);
        assert!(!numbered(&d.log(), 1).exists());
    }

    #[test]
    fn 空文件不算满() {
        let d = TmpDir::new("capempty");
        d.write(&d.log(), "");
        assert_eq!(rotate_if_large(&d.log(), 5, 1).unwrap(), None);
        assert!(d.log().exists());
    }

    #[test]
    fn 文件不在时按没满处理() {
        let d = TmpDir::new("capnone");
        assert_eq!(rotate_if_large(&d.log(), 5, 1).unwrap(), None);
    }

    #[test]
    fn 反复切也守份数() {
        let d = TmpDir::new("caprepeat");
        for i in 0..10 {
            // 每次写满 → 切 → 再写满，模拟一次运行里被大小顶穿十次。
            d.write(&d.log(), &format!("{:0>8}", i));
            let r = rotate_if_large(&d.log(), 2, 8);
            assert!(r.unwrap().is_some(), "第 {i} 次该切");
        }
        d.write(&d.log(), "last");
        let kept: Vec<String> = (1..=3)
            .filter_map(|i| std::fs::read_to_string(numbered(&d.log(), i)).ok())
            .collect();
        assert_eq!(kept, vec!["00000009"], "keep=2 时盘上只有 .1 和当前这份");
        assert!(!numbered(&d.log(), 2).exists());
    }

    #[test]
    fn 名字带点的目录不算错() {
        let d = TmpDir::new("dotdir");
        let p = d.0.join("a.b").join("isled.log");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
        let r = rotate(&p, 2).unwrap().unwrap();
        assert_eq!(r.keep, 2);
        assert!(numbered(&p, 1).exists());
    }
}
