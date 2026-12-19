//! H5 静态包索引（`砾索引.toml`）。
//!
//! 边界先说清：本项目**不跑服务器**，所以这里只做「静态索引」——一个能放在
//! GitHub raw / 本地目录里的文本文件，`micc` 读它、按版本约束挑版本、取内容、
//! 按 H4 的 FNV-1a64 目录哈希校验。上传、鉴权、元数据检索等注册中心能力
//! 不在本轮范围内。
//!
//! 索引格式复用 `砾包.toml` 的 TOML 子集解析器（同一份 `parse_field`），
//! 不引入任何外部依赖，也不新增 TOML/JSON 解析代码。

use crate::error::{CompileError, Result};
use crate::pack_manifest::{parse_field, strip_comment, Constraint, Val, Version};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const INDEX_NAME: &str = "砾索引.toml";

/// 索引里的一条包记录。
#[derive(Clone, Debug)]
pub struct IndexEntry {
    pub name: String,
    pub version: Version,
    /// 本地目录、`file:` 路径，或 `http(s)://` 归档地址。
    pub source: String,
    /// H4 的目录内容哈希：`fnv1a64:xxxxxxxxxxxxxxxx`。
    pub hash: String,
    /// 可选：相对索引目录的文档路径（`micc publish` 生成的 HTML）。
    pub doc: Option<String>,
    /// LI079：包声明用到的原生模块（`砾包.toml` 的 `原生`）；旧索引没有这项 = 未知。
    pub native_mods: Vec<String>,
    /// LI079：包声明能跑的板（`砾包.toml` 的 `目标板`）；旧索引没有这项 = 未知。
    pub target_boards: Vec<String>,
}

#[derive(Debug)]
pub struct Index {
    pub by_name: BTreeMap<String, Vec<IndexEntry>>,
    /// 本地索引所在目录；相对 `来源` 按它解析。HTTP 索引没有基准目录。
    pub base_dir: Option<PathBuf>,
}

fn idx_err(line: usize, msg: impl Into<String>) -> CompileError {
    CompileError::new(
        "E132",
        line as u32,
        1,
        format!("索引 {}：{}", INDEX_NAME, msg.into()),
    )
}

/// 索引签名校验参数：OpenSSH `allowed_signers` 允许列表 + 签名身份。
///
/// 用的是系统 `ssh-keygen -Y sign/verify`，不自造密码学、不引第三方库；
/// 撤销靠允许列表里的 `@revoked` 标记（OpenSSH 自带语义）。
#[derive(Clone, Debug)]
pub struct VerifyKey {
    pub allowed_signers: PathBuf,
    pub identity: String,
}

/// 签名命名空间：固定值，避免同一个密钥在别的用途上的签名被拿来顶替。
pub const SIGN_NAMESPACE: &str = "li-index";

fn sig_err(msg: impl Into<String>) -> CompileError {
    CompileError::new("E145", 1, 1, msg)
}

/// `砾索引.toml` → `砾索引.toml.sig`（OpenSSH 的固定命名，不能换）。
pub fn sig_path(index: &Path) -> PathBuf {
    let mut s = index.as_os_str().to_os_string();
    s.push(".sig");
    PathBuf::from(s)
}

fn combined_output(o: &std::process::Output) -> String {
    // 注意：`ssh-keygen -Y verify` 的失败原因写在 stdout，不在 stderr。
    let mut s = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
    if !err.is_empty() {
        if !s.is_empty() {
            s.push('；');
        }
        s.push_str(&err);
    }
    if s.is_empty() {
        s = "（ssh-keygen 没有输出）".to_string();
    }
    s
}

/// 签名/校验用的临时文件序号。
static SIG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// ASCII 临时文件：Windows 版 ssh-keygen 走 ANSI，中文路径（如 `砾索引.toml.sig`）会打不开。
fn sig_staging(name: &str) -> PathBuf {
    let n = SIG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("li-sign-{}-{}-{}", std::process::id(), n, name))
}

/// 用 `ssh-keygen -Y sign` 给索标签名，签名写在索引旁边的 `.sig`。
///
/// 签的是文件内容（SSHSIG 只哈希内容），所以先把索引复制成 ASCII 临时名再签，
/// 签完把 `.sig` 搬回去——Windows 上 ssh-keygen 打不开中文路径。
pub fn sign_index(index: &Path, key: &Path) -> Result<()> {
    let staged = sig_staging("index.toml");
    let staged_sig = sig_path(&staged);
    if let Err(e) = std::fs::copy(index, &staged) {
        return Err(sig_err(format!(
            "签名失败：复制 {} 到临时文件出错（{}）",
            index.display(),
            e
        )));
    }
    let _ = std::fs::remove_file(&staged_sig);
    let out = std::process::Command::new("ssh-keygen")
        .args(["-Y", "sign", "-f"])
        .arg(key)
        .args(["-n", SIGN_NAMESPACE])
        .arg(&staged)
        .output();
    let result = match out {
        Ok(o) if o.status.success() => std::fs::copy(&staged_sig, sig_path(index))
            .map(|_| ())
            .map_err(|e| sig_err(format!("签名失败：写不了 {}（{}）", sig_path(index).display(), e))),
        Ok(o) => Err(sig_err(format!(
            "签名失败：ssh-keygen 退出码 {:?}；{}",
            o.status.code(),
            combined_output(&o)
        ))
        .with_hint("私钥带口令时 ssh-keygen 要交互输入；请用无口令的专用签名密钥，或先把它加进 ssh-agent 再用公钥路径签名")),
        Err(e) => Err(sig_err(format!("签名失败：找不到 ssh-keygen（{}）", e))
            .with_hint("OpenSSH 8.0+ 自带 -Y sign；Windows 可用 Git for Windows 的 ssh-keygen")),
    };
    let _ = std::fs::remove_file(&staged);
    let _ = std::fs::remove_file(&staged_sig);
    result
}

/// 校验索引旁的公网签名，不通过时报 E145。
pub fn verify_signature(index: &Path, key: &VerifyKey) -> Result<()> {
    let sig = sig_path(index);
    if !sig.is_file() {
        return Err(sig_err(format!("索引缺少签名文件 {}", sig.display()))
            .with_hint("发布方要用 micc publish --签名密钥 重新发布；只想按旧行为做哈希校验时去掉 --公钥"));
    }
    if !key.allowed_signers.is_file() {
        return Err(sig_err(format!(
            "读不了公钥允许列表 {}",
            key.allowed_signers.display()
        ))
        .with_hint("--公钥 指向 OpenSSH allowed_signers 格式：每行「身份 公钥 [注释]」"));
    }
    // 签名与允许列表都是公开数据，复制成 ASCII 临时名，绕开 Windows ssh-keygen 的 ANSI 路径。
    let staged_sig = sig_staging("index.sig");
    let staged_allowed = sig_staging("allowed_signers");
    if std::fs::copy(&sig, &staged_sig).is_err() || std::fs::copy(&key.allowed_signers, &staged_allowed).is_err() {
        let _ = std::fs::remove_file(&staged_sig);
        let _ = std::fs::remove_file(&staged_allowed);
        return Err(sig_err("签名校验失败：读不了签名或公钥允许列表".to_string()));
    }
    let stdin = std::fs::File::open(index);
    let result = match stdin {
        Ok(f) => {
            let out = std::process::Command::new("ssh-keygen")
                .args(["-Y", "verify", "-f"])
                .arg(&staged_allowed)
                .args(["-I", &key.identity, "-n", SIGN_NAMESPACE, "-s"])
                .arg(&staged_sig)
                .stdin(std::process::Stdio::from(f))
                .output();
            match out {
                Ok(o) if o.status.success() => Ok(()),
                Ok(o) => Err(sig_err(format!(
                    "索引签名校验失败：{}",
                    combined_output(&o)
                ))
                .with_hint("确认索引未被改动、--公钥 与发布方私钥配对、且该公钥没有在允许列表里用 @revoked 撤销；身份默认 li，可用 --签名身份 改")),
                Err(e) => Err(sig_err(format!("签名校验失败：找不到 ssh-keygen（{}）", e))
                    .with_hint("OpenSSH 8.0+ 自带 -Y verify；Windows 可用 Git for Windows 的 ssh-keygen")),
            }
        }
        Err(e) => Err(sig_err(format!("读不了 {}：{}", index.display(), e))),
    };
    let _ = std::fs::remove_file(&staged_sig);
    let _ = std::fs::remove_file(&staged_allowed);
    result
}

/// 读入索引：支持本地路径、`file:` 前缀与 `http(s)://`。
///
/// 给了 `verify` 就要求索引带 `.sig` 并通过校验；不给则保持旧行为（只做哈希校验）。
pub fn load_index(
    source: &str,
    temp: &mut TempDirs,
    verify: Option<&VerifyKey>,
) -> Result<Index> {
    let source = source.trim();
    if is_http(source) {
        let work = temp.alloc()?;
        let file = work.join("砾索引.toml");
        curl_download(source, &file)?;
        if let Some(k) = verify {
            let sig_url = format!("{}.sig", source);
            curl_download(&sig_url, &sig_path(&file)).map_err(|_| {
                sig_err(format!("下载索引签名 {} 失败", sig_url))
                    .with_hint("确认发布方已用 --签名密钥 生成并上传 .sig，或去掉 --公钥 只做哈希校验")
            })?;
            verify_signature(&file, k)?;
        }
        let text = read_index_text(&file)?;
        return parse_index(&text, None);
    }
    let path = strip_file_prefix(source);
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map_err(|e| idx_err(1, format!("取当前目录失败：{}", e)))?
            .join(path)
    };
    if !path.is_file() {
        return Err(idx_err(
            1,
            format!("读不了 {}：文件不存在（用 --索引 指定索引文件，或放到包目录下）", path.display()),
        ));
    }
    if let Some(k) = verify {
        verify_signature(&path, k)?;
    }
    let text = read_index_text(&path)?;
    let base = path.parent().map(|p| p.to_path_buf());
    parse_index(&text, base)
}

fn read_index_text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)
        .map_err(|e| idx_err(1, format!("读不了 {}：{}", path.display(), e)))?;
    let mut text = String::from_utf8(bytes)
        .map_err(|_| idx_err(1, format!("{} 不是 UTF-8 文本", path.display())))?;
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    Ok(text)
}

/// 解析索引文本。`base_dir` 只在本地索引时给出。
pub fn parse_index(text: &str, base_dir: Option<PathBuf>) -> Result<Index> {
    let mut section = String::new();
    let mut version_ok = false;
    let mut by_name: BTreeMap<String, Vec<IndexEntry>> = BTreeMap::new();
    let mut seen: Vec<(String, Version)> = Vec::new();

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
                return Err(idx_err(line_no, "表头缺少右方括号"));
            };
            let name = inner.trim();
            if name != "包" {
                return Err(idx_err(
                    line_no,
                    format!("不认识的表「{}」；只支持 [包]", name),
                ));
            }
            section = name.to_string();
            continue;
        }
        let Some((key, value)) = parse_field(line) else {
            return Err(idx_err(line_no, "这一行不是 键 = 值 的形式"));
        };
        if section.is_empty() {
            if key == "索引版本" {
                match value {
                    Val::Int(1) => version_ok = true,
                    _ => return Err(idx_err(line_no, "只认识 索引版本 = 1")),
                }
            }
            continue;
        }
        // [包] 里：`"名字@版本" = { 来源 = "...", 校验 = "fnv1a64:..." }`
        let Some((name, version)) = split_key(&key) else {
            return Err(idx_err(
                line_no,
                format!("条目「{}」要写成 名字@主.次.修订", key),
            ));
        };
        let Some(fields) = as_table(value) else {
            return Err(idx_err(
                line_no,
                format!("条目「{}」要写成 {{ 来源 = \"...\", 校验 = \"...\" }}", key),
            ));
        };
        let mut source = String::new();
        let mut hash = String::new();
        let mut doc: Option<String> = None;
        let mut native_mods: Vec<String> = Vec::new();
        let mut target_boards: Vec<String> = Vec::new();
        for (k, v) in fields {
            match k.as_str() {
                "来源" => source = field_str(line_no, &key, &k, v)?,
                "校验" => hash = field_str(line_no, &key, &k, v)?,
                "文档" => doc = Some(field_str(line_no, &key, &k, v)?),
                "原生" => native_mods = field_arr(line_no, &key, &k, v)?,
                "目标板" => {
                    let list = field_arr(line_no, &key, &k, v)?;
                    for b in &list {
                        if crate::native_spec::board_name(b).is_none() {
                            return Err(idx_err(
                                line_no,
                                format!(
                                    "条目「{}」的目标板「{}」不是已知板；可用：{}",
                                    key,
                                    b,
                                    crate::native_spec::board_ids()
                                ),
                            ));
                        }
                        if target_boards.contains(b) {
                            return Err(idx_err(
                                line_no,
                                format!("条目「{}」的目标板「{}」重复", key, b),
                            ));
                        }
                        target_boards.push(b.clone());
                    }
                }
                other => {
                    return Err(idx_err(
                        line_no,
                        format!("条目「{}」里不认识的字段「{}」", key, other),
                    ))
                }
            }
        }
        if source.trim().is_empty() {
            return Err(idx_err(line_no, format!("条目「{}」缺少 来源", key)));
        }
        if hash.trim().is_empty() {
            return Err(idx_err(line_no, format!("条目「{}」缺少 校验", key)));
        }
        if !valid_hash(&hash) {
            return Err(idx_err(
                line_no,
                format!(
                    "条目「{}」的校验「{}」不合法；应为 fnv1a64: 加 16 位十六进制",
                    key, hash
                ),
            ));
        }
        hash = hash.to_ascii_lowercase();
        if let Some(path) = &doc {
            if path.trim().is_empty() {
                return Err(idx_err(line_no, format!("条目「{}」的 文档 不能为空", key)));
            }
        }
        if seen.iter().any(|(n, v)| n == &name && *v == version) {
            return Err(idx_err(
                line_no,
                format!("条目「{}」重复（同一包同一版本只能出现一次）", key),
            ));
        }
        seen.push((name.to_string(), version));
        by_name.entry(name.to_string()).or_default().push(IndexEntry {
            name: name.to_string(),
            version,
            source,
            hash,
            doc,
            native_mods,
            target_boards,
        });
    }

    if !version_ok {
        return Err(idx_err(1, "缺少 索引版本 = 1"));
    }
    Ok(Index { by_name, base_dir })
}

fn split_key(key: &str) -> Option<(String, Version)> {
    let (name, ver) = key.rsplit_once('@')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    for bad in ['.', ':', '/', '\\', '#', ' ', '\t'] {
        if name.contains(bad) {
            return None;
        }
    }
    Some((name.to_string(), Version::parse(ver)?))
}

fn valid_hash(hash: &str) -> bool {
    match hash.strip_prefix("fnv1a64:") {
        Some(rest) => rest.len() == 16 && rest.chars().all(|c| c.is_ascii_hexdigit()),
        None => false,
    }
}

fn as_table(v: Val) -> Option<Vec<(String, Val)>> {
    match v {
        Val::Table(t) => Some(t),
        _ => None,
    }
}

/// 条目里的字符串字段；写成数组时报 E132 并点名字段。
fn field_str(line: usize, entry: &str, field: &str, v: Val) -> Result<String> {
    v.as_str().ok_or_else(|| {
        idx_err(
            line,
            format!("条目「{}」的 {} 要写字符串", entry, field),
        )
    })
}

/// 条目里的数组字段（`原生` / `目标板`）；空字符串不要，避免写出「看起来声明了其实没声明」。
fn field_arr(line: usize, entry: &str, field: &str, v: Val) -> Result<Vec<String>> {
    match v {
        Val::Arr(a) => {
            for s in &a {
                if s.trim().is_empty() {
                    return Err(idx_err(
                        line,
                        format!("条目「{}」的 {} 里有空字符串", entry, field),
                    ));
                }
            }
            Ok(a)
        }
        _ => Err(idx_err(
            line,
            format!(
                "条目「{}」的 {} 要写字符串数组，例如 [\"a\", \"b\"]",
                entry, field
            ),
        )),
    }
}

impl IndexEntry {
    /// LI079：`search --板` 与包站共用的「可运行板」判定。
    ///
    /// - 声明了 `目标板`：该板必须在声明里；
    /// - `原生` 里能在本机规格里查到的模块：都必须支持该板；
    /// - 查不到的模块名（第三方原生模块）算「未知」，不因此排除；
    /// - 两项都空 = 未知（旧索引条目），返回 `None`，由调用方决定怎么展示。
    pub fn runnable_boards(&self) -> Option<Vec<&'static str>> {
        if self.native_mods.is_empty() && self.target_boards.is_empty() {
            return None;
        }
        let known: Vec<&str> = self
            .native_mods
            .iter()
            .filter(|m| crate::native_spec::module(m).is_some())
            .map(|m| m.as_str())
            .collect();
        Some(
            crate::native_spec::BOARDS
                .iter()
                .filter(|b| {
                    if !self.target_boards.is_empty()
                        && !self.target_boards.iter().any(|t| t == b.id)
                    {
                        return false;
                    }
                    known
                        .iter()
                        .all(|m| crate::native_spec::module_supported_on(m, b.id))
                })
                .map(|b| b.id)
                .collect(),
        )
    }
}

impl Index {
    /// 按名字与约束挑版本：满足约束的版本里取最高者。
    pub fn select<'a>(&'a self, name: &str, constraint: &Constraint) -> Result<&'a IndexEntry> {
        let Some(list) = self.by_name.get(name) else {
            return Err(CompileError::new(
                "E133",
                1,
                1,
                format!("索引里没有包「{}」", name),
            )
            .with_hint("检查包名拼写；该包可能还没发布进这份索引"));
        };
        let best = list
            .iter()
            .filter(|e| constraint.allows(e.version))
            .max_by_key(|e| e.version);
        match best {
            Some(e) => Ok(e),
            None => {
                let mut available: Vec<String> =
                    list.iter().map(|e| e.version.to_string()).collect();
                available.sort();
                Err(CompileError::new(
                    "E134",
                    1,
                    1,
                    format!(
                        "索引里没有满足「{}」{} 的版本",
                        name,
                        constraint.text()
                    ),
                )
                .with_hint(format!(
                    "索引现有版本：{}；可以放宽 版本 约束，或等索引里发布满足条件的版本",
                    available.join("、")
                )))
            }
        }
    }

    /// 把条目内容准备好，返回一个可读的包目录。
    ///
    /// - 本地 `file:`/相对/绝对路径：直接返回该目录（不复制）。
    /// - `http(s)://`：用系统 `curl` 下载归档，再用系统 `tar` 解包。
    pub fn materialize(&self, entry: &IndexEntry, temp: &mut TempDirs) -> Result<PathBuf> {
        let source = entry.source.trim();
        if is_http(source) {
            let work = temp.alloc()?;
            let archive = work.join("包归档");
            let unpacked = work.join("解包");
            std::fs::create_dir_all(&unpacked)
                .map_err(|e| idx_err(1, format!("建不了临时目录 {}：{}", unpacked.display(), e)))?;
            curl_download(source, &archive)?;
            extract_archive(&archive, &unpacked)?;
            Ok(unwrap_single_dir(unpacked))
        } else {
            let raw = strip_file_prefix(source);
            if raw.is_relative() && self.base_dir.is_none() {
                return Err(CompileError::new(
                    "E135",
                    1,
                    1,
                    format!(
                        "包「{}」{} 的来源是相对路径「{}」，但索引来自 HTTP，没有基准目录",
                        entry.name, entry.version, source
                    ),
                )
                .with_hint("远程索引里的 来源 请写绝对路径或 http(s):// 地址"));
            }
            let dir = local_source_path(source, self.base_dir.as_deref());
            if dir.is_file() {
                // 本地归档（`micc pack --源码` 的产物或任意 zip/tar）：解包后再走目录校验。
                let work = temp.alloc()?;
                let unpacked = work.join("解包");
                std::fs::create_dir_all(&unpacked).map_err(|e| {
                    idx_err(1, format!("建不了临时目录 {}：{}", unpacked.display(), e))
                })?;
                extract_archive(&dir, &unpacked)?;
                return Ok(unwrap_single_dir(unpacked));
            }
            if !dir.is_dir() {
                return Err(CompileError::new(
                    "E135",
                    1,
                    1,
                    format!(
                        "包「{}」{} 的来源 {} 既不是目录也不是归档文件；本地来源只接受目录或 .zip/.tar/.tar.gz",
                        entry.name,
                        entry.version,
                        dir.display()
                    ),
                ));
            }
            Ok(dir)
        }
    }
}

/// 校验目录内容与索引条目一致（名字/版本另由调用方核对清单）。
pub fn verify_entry(entry: &IndexEntry, dir: &Path) -> Result<()> {
    let got = crate::pack_resolve::dir_hash(dir)?;
    if got != entry.hash {
        return Err(CompileError::new(
            "E136",
            1,
            1,
            format!(
                "包「{}」{} 的内容与索引不一致（索引 {}，实际 {}）",
                entry.name, entry.version, entry.hash, got
            ),
        )
        .with_hint("内容可能被改动，或索引里的 校验 填错了；确认来源后重新生成索引"));
    }
    Ok(())
}

fn is_http(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

fn strip_file_prefix(s: &str) -> PathBuf {
    // `file:///C:/x` → `C:/x`；`file:相对/路径` 保持原样。
    if let Some(rest) = s.strip_prefix("file://") {
        return PathBuf::from(rest.strip_prefix('/').unwrap_or(rest));
    }
    if let Some(rest) = s.strip_prefix("file:") {
        return PathBuf::from(rest);
    }
    PathBuf::from(s)
}

fn local_source_path(source: &str, base_dir: Option<&Path>) -> PathBuf {
    let p = strip_file_prefix(source);
    if p.is_absolute() {
        return p;
    }
    base_dir
        .map(|b| b.join(&p))
        .unwrap_or_else(|| PathBuf::from(&p))
}

fn curl_download(url: &str, out: &Path) -> Result<()> {
    let status = std::process::Command::new("curl")
        .args(["-fsSL", "--retry", "2", "-o"])
        .arg(out)
        .arg(url)
        .status()
        .map_err(|e| {
            CompileError::new(
                "E135",
                1,
                1,
                format!("下载 {} 失败：找不到系统 curl（{}）", url, e),
            )
            .with_hint("本机需要可用的 curl；Windows 10/11 自带，其他系统请先确认 curl 在 PATH 里")
        })?;
    if !status.success() {
        return Err(CompileError::new(
            "E135",
            1,
            1,
            format!("下载 {} 失败：curl 退出码 {:?}", url, status.code()),
        ));
    }
    Ok(())
}

/// 是否 ZIP：按文件头「PK」+ 类型判断。
///
/// 不能只看扩展名——HTTP 索引下载的归档落在临时目录里叫 `包归档`，没有 `.zip` 后缀，
/// 按扩展名会漏掉 Linux 上的 unzip 回退。
fn is_zip_archive(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 4];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)) {
        Ok(()) => {
            magic[0] == b'P'
                && magic[1] == b'K'
                && ((magic[2] == 3 && magic[3] == 4)
                    || (magic[2] == 5 && magic[3] == 6)
                    || (magic[2] == 7 && magic[3] == 8))
        }
        Err(_) => false,
    }
}

/// 解包用的临时序号，保证同一进程内并发调用不撞名。
#[cfg(windows)]
static STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn extract_archive(archive: &Path, dest: &Path) -> Result<()> {
    // Windows 的 tar 走 ANSI：中文路径会报 `Failed to open '...\???'`，
    // zip 里的中文条目名也会被判成 `empty or unreadable filename`。
    // 所以 zip 交给 .NET 的 ZipFile（天然 Unicode）；其它归档至少先把路径搬到 ASCII
    // 临时目录，避免连归档都打不开。
    #[cfg(windows)]
    {
        if is_zip_archive(archive) {
            return extract_zip_windows(archive, dest);
        }
        if !archive.to_string_lossy().is_ascii() || !dest.to_string_lossy().is_ascii() {
            return extract_with_ascii_staging(archive, dest);
        }
    }
    extract_archive_direct(archive, dest)
}

/// Windows：用 .NET 的 `ZipFile.ExtractToDirectory` 解 zip（按 UTF-8 读条目名）。
///
/// 不直接用 `Expand-Archive -Force`：PowerShell 7.5 / .NET 9 上 `-Force` 会走
/// `ExtractToDirectory(string, string, bool)` 三参重载并报「Cannot find an overload」，
/// CI 的较新 runner 必现。这里先清空目标目录，再调两参重载，5.1 与 7.x 都稳定。
///
/// HTTP 下载的归档在临时目录里叫 `包归档`，一律先复制成 ASCII 的 `.zip` 再解，同时避开中文路径。
#[cfg(windows)]
fn extract_zip_windows(archive: &Path, dest: &Path) -> Result<()> {
    use std::process::Command;
    std::fs::create_dir_all(dest)
        .map_err(|e| idx_err(1, format!("建不了目录 {}：{}", dest.display(), e)))?;
    let seq = STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!("li-unpack-{}-{}", std::process::id(), seq));
    let staged = work.join("a.zip");
    let run = std::fs::create_dir_all(&work)
        .map_err(|e| idx_err(1, format!("建不了临时目录 {}：{}", work.display(), e)))
        .and_then(|_| {
            std::fs::copy(archive, &staged)
                .map_err(|e| idx_err(1, format!("复制归档 {} 失败：{}", archive.display(), e)))
        })
        .and_then(|_| {
            let script = format!(
                "$ErrorActionPreference='Stop'; \
                 Add-Type -AssemblyName System.IO.Compression.FileSystem; \
                 $dst='{}'; \
                 if (Test-Path -LiteralPath $dst) {{ Get-ChildItem -LiteralPath $dst -Force | Remove-Item -Recurse -Force }}; \
                 [System.IO.Compression.ZipFile]::ExtractToDirectory('{}', $dst)",
                ps_quote(dest),
                ps_quote(&staged)
            );
            match Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .status()
            {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => Err(CompileError::new(
                    "E135",
                    1,
                    1,
                    format!("解包 {} 失败：ZipFile 退出码 {:?}", archive.display(), s.code()),
                )
                .with_hint("确认归档本身完好；解 zip 走 .NET 的 ZipFile.ExtractToDirectory")),
                Err(e) => Err(CompileError::new(
                    "E135",
                    1,
                    1,
                    format!("解包 {} 失败：找不到 powershell（{}）", archive.display(), e),
                )
                .with_hint("Windows 自带的 powershell.exe 应在 PATH 里")),
            }
        });
    let _ = std::fs::remove_dir_all(&work);
    run
}

#[cfg(windows)]
fn ps_quote(p: &Path) -> String {
    p.to_string_lossy().replace('\'', "''")
}

#[cfg(windows)]
fn extract_with_ascii_staging(archive: &Path, dest: &Path) -> Result<()> {
    let seq = STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!("li-unpack-{}-{}", std::process::id(), seq));
    let staged = work.join(if is_zip_archive(archive) { "a.zip" } else { "a.tar" });
    let out = work.join("out");
    let result = std::fs::create_dir_all(&out)
        .map_err(|e| idx_err(1, format!("建不了临时目录 {}：{}", out.display(), e)))
        .and_then(|_| {
            std::fs::copy(archive, &staged).map_err(|e| {
                idx_err(1, format!("复制归档 {} 失败：{}", archive.display(), e))
            })
        })
        .and_then(|_| extract_archive_direct(&staged, &out))
        .and_then(|_| move_tree(&out, dest));
    let _ = std::fs::remove_dir_all(&work);
    result
}

#[cfg(windows)]
fn move_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)
        .map_err(|e| idx_err(1, format!("建不了目录 {}：{}", to.display(), e)))?;
    let entries = std::fs::read_dir(from)
        .map_err(|e| idx_err(1, format!("读不了目录 {}：{}", from.display(), e)))?;
    for entry in entries {
        let entry = entry.map_err(|e| idx_err(1, format!("读目录项失败：{}", e)))?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if src.is_dir() {
            move_tree(&src, &dst)?;
        } else if std::fs::rename(&src, &dst).is_err() {
            std::fs::copy(&src, &dst)
                .map_err(|e| idx_err(1, format!("搬移 {} 失败：{}", src.display(), e)))?;
        }
    }
    Ok(())
}

fn extract_archive_direct(archive: &Path, dest: &Path) -> Result<()> {
    let tar_err = match std::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .status()
    {
        Ok(s) if s.success() => return Ok(()),
        Ok(s) => format!("tar 退出码 {:?}", s.code()),
        Err(e) => format!("找不到系统 tar（{}）", e),
    };

    // Linux 的 GNU tar 不能解 .zip（Windows/macOS 的 bsdtar 可以）；退回 unzip。
    if is_zip_archive(archive) {
        match std::process::Command::new("unzip")
            .args(["-q", "-o"])
            .arg(archive)
            .arg("-d")
            .arg(dest)
            .status()
        {
            Ok(s) if s.success() => return Ok(()),
            Ok(s) => {
                return Err(CompileError::new(
                    "E135",
                    1,
                    1,
                    format!(
                        "解包 {} 失败：{}；unzip 退出码 {:?}",
                        archive.display(),
                        tar_err,
                        s.code()
                    ),
                )
                .with_hint("安装 unzip，或把归档改成 .tar.gz"));
            }
            Err(e) => {
                return Err(CompileError::new(
                    "E135",
                    1,
                    1,
                    format!(
                        "解包 {} 失败：{}；找不到系统 unzip（{}）",
                        archive.display(),
                        tar_err,
                        e
                    ),
                )
                .with_hint("Linux 解 .zip 需要 unzip；也可以改用 .tar.gz"));
            }
        }
    }

    Err(CompileError::new(
        "E135",
        1,
        1,
        format!("解包 {} 失败：{}", archive.display(), tar_err),
    )
    .with_hint("HTTP 来源支持 .tar/.tar.gz；Windows/macOS 的 tar 也能解 .zip，Linux 需要 unzip"))
}

/// GitHub 的 release zip 常带一层顶层目录；只有一层且根下没有清单时下钻。
fn unwrap_single_dir(dir: PathBuf) -> PathBuf {
    if dir.join(crate::pack_manifest::MANIFEST_NAME).is_file() {
        return dir;
    }
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return dir;
    };
    let mut children: Vec<PathBuf> = Vec::new();
    for ent in rd.flatten() {
        if ent.path().is_dir() {
            children.push(ent.path());
        }
    }
    if children.len() == 1 && children[0].join(crate::pack_manifest::MANIFEST_NAME).is_file() {
        children.remove(0)
    } else {
        dir
    }
}

/// 临时目录看守：离开作用域统一删除，失败也不留垃圾。
pub struct TempDirs {
    dirs: Vec<PathBuf>,
    seq: u32,
}

impl TempDirs {
    pub fn new() -> Self {
        Self {
            dirs: Vec::new(),
            seq: 0,
        }
    }

    pub fn alloc(&mut self) -> Result<PathBuf> {
        self.seq += 1;
        let dir = std::env::temp_dir().join(format!(
            "li-micc-{}-{}",
            std::process::id(),
            self.seq
        ));
        std::fs::create_dir_all(&dir)
            .map_err(|e| idx_err(1, format!("建不了临时目录 {}：{}", dir.display(), e)))?;
        self.dirs.push(dir.clone());
        Ok(dir)
    }
}

impl Drop for TempDirs {
    fn drop(&mut self) {
        for d in &self.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
