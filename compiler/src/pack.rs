//! H4 最小可用切分：`micc pack` 与 `micc install`。
//!
//! 只做源码包：多个本地包在源码层合并成一个 Program，产出单个 `.jmb`。
//! 不改 JMB 格式、不改 VM，目标侧新增 0 B。

use crate::ast::{Stmt, StmtKind};
use crate::codegen;
use crate::error::{CompileError, Result};
use crate::lexer;
use crate::native_spec;
use crate::pack_manifest;
use crate::pack_merge::{self, Unit};
use crate::pack_resolve::{self, Resolved, Tree};
use crate::parser::Parser;
use crate::stdlib_spec;
use crate::vm_spec;
use crate::writer;
use crate::zip;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// 堆预算只允许用到 80%，留出运行期波动空间。
const HEAP_USE_PERCENT: u64 = 80;
/// 归档里的清单文件名（固定，不放包名，便于 `micc verify` 直接找）。
const LIST_NAME: &str = "清单.toml";
const MANIFEST_NAME_LOCAL: &str = "砾包.toml";

struct Opts {
    dir: PathBuf,
    out: Option<PathBuf>,
    offline: bool,
    strip_debug: bool,
    no_assert: bool,
    /// `--strict-type`：编译时校验类型标注。
    strict_type: bool,
    /// LI065 超指令（默认开，`--no-super` 关闭）。
    super_ops: bool,
    index: Option<String>,
    /// `--公钥`：OpenSSH allowed_signers 允许列表；给了就要求索引带签名且校验通过。
    pubkey: Option<PathBuf>,
    /// `--签名身份`：允许列表里的身份，默认 `li`。
    identity: String,
    archive: bool,
    /// `--源码`：归档内容换成源码包（`砾包.toml` + `.jsh`），供 `micc install` 消费。
    source_archive: bool,
    /// LI078：`--板`。给了就按能力矩阵校验合并后的全部 `导入`；只在源码包上生效。
    board: Option<String>,
}

fn parse_opts(args: &[String], allow_out: bool, allow_index: bool) -> Result<Opts> {
    let mut dir = PathBuf::from(".");
    let mut out = None;
    let mut offline = false;
    let mut archive = false;
    let mut source_archive = false;
    let mut strip_debug = false;
    let mut no_assert = false;
    let mut strict_type = false;
    let mut super_ops = true;
    let mut index = None;
    let mut pubkey = None;
    let mut identity = String::from("li");
    let mut board: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--目录" | "--dir" => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--目录 后面要跟包目录"));
                }
                dir = PathBuf::from(&args[i]);
            }
            "-o" | "--输出" | "--out" if allow_out => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("-o 后面要跟输出文件"));
                }
                out = Some(PathBuf::from(&args[i]));
            }
            "--索引" | "--index" if allow_index => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--索引 后面要跟索引文件或 URL"));
                }
                index = Some(args[i].clone());
            }
            "--公钥" | "--pubkey" if allow_index => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--公钥 后面要跟 allowed_signers 文件"));
                }
                pubkey = Some(PathBuf::from(&args[i]));
            }
            "--签名身份" | "--signer" if allow_index => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--签名身份 后面要跟身份名"));
                }
                identity = args[i].clone();
            }
            "--离线" | "--offline" => offline = true,
            "--归档" | "--archive" => archive = true,
            "--源码" | "--source-archive" => {
                source_archive = true;
                archive = true;
            }
            "--strip-debug" => strip_debug = true,
            "--no-assert" => no_assert = true,
            "--strict-type" => strict_type = true,
            "--no-super" => super_ops = false,
            // LI078：包级按板门禁（只对 `micc pack` 有效；归档 / 安装 / hash 不接受）。
            "--板" | "--board" if allow_out => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--板 后面要跟 host / f103 / esp32c3"));
                }
                if native_spec::board_name(&args[i]).is_none() {
                    return Err(usage_err(format!(
                        "未知的板「{}」；可用：{}",
                        args[i],
                        native_spec::board_ids()
                    )));
                }
                board = Some(args[i].clone());
            }
            "-h" | "--help" => {
                return Err(usage_err("micc pack / micc install / micc hash / micc verify"))
            }
            other => return Err(usage_err(format!("不认识的参数：{}", other))),
        }
        i += 1;
    }
    Ok(Opts {
        dir,
        out,
        offline,
        strip_debug,
        no_assert,
        strict_type,
        super_ops,
        index,
        pubkey,
        identity,
        archive,
        source_archive,
        board,
    })
}

fn usage_err(msg: impl Into<String>) -> CompileError {
    CompileError::new("E125", 1, 1, msg)
}

pub fn cmd_pack(args: &[String]) -> i32 {
    match do_pack(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

pub fn cmd_install(args: &[String]) -> i32 {
    match do_install(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

/// `micc hash`：算目录内容哈希，供发布者手写静态索引时填 校验。
pub fn cmd_hash(args: &[String]) -> i32 {
    match do_hash(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn do_hash(args: &[String]) -> Result<()> {
    let opts = parse_opts(args, false, false)?;
    if !opts.dir.is_dir() {
        return Err(usage_err(format!("包目录不存在：{}", opts.dir.display())));
    }
    println!("{}", pack_resolve::dir_hash(&opts.dir)?);
    Ok(())
}

fn do_pack(args: &[String]) -> Result<()> {
    let opts = parse_opts(args, true, false)?;
    let tree = load_tree(&opts)?;
    // LI078：`--板` 只对需要编译的源码包有意义——`--源码` 归档与二进制包没有可校验的源码。
    if opts.board.is_some() && (opts.source_archive || tree.root.manifest.product.is_some()) {
        return Err(usage_err(
            "`--板` 只校验需要编译的源码包；`--源码` 归档 / 二进制包没有源码，去掉 --板",
        ));
    }
    if opts.source_archive {
        return pack_source_archive(&opts, &tree);
    }
    if let Some(product) = tree.root.manifest.product.clone() {
        return pack_binary(&opts, &tree, &product);
    }

    let mut units: Vec<Unit> = Vec::new();
    for dep in &tree.deps {
        let loaded = load_package(&dep.dir, &dep.manifest)?;
        let mut unit = Unit::new(
            dep.manifest.name.clone(),
            false,
            loaded.stmts,
            dep.manifest.exports.clone(),
            dep.manifest.export_types.clone(),
            entry_display(dep),
        );
        unit.files = loaded.files;
        unit.stmt_files = loaded.stmt_files;
        pack_merge::check_dependency_top_level(&unit)?;
        if let Some(exports) = &unit.exports {
            for n in exports {
                if unit.private.contains(n) {
                    return Err(CompileError::new(
                        "E144",
                        1,
                        1,
                        format!(
                            "包「{}」的 [导出] 名字 列了私有声明「{}」；私有名字不能导出",
                            unit.name, n
                        ),
                    ));
                }
                if !unit.globals.contains(n) {
                    return Err(CompileError::new(
                        "E125",
                        1,
                        1,
                        format!(
                            "包「{}」的 [导出] 列了「{}」，但它的顶层没有这个名字",
                            unit.name, n
                        ),
                    ));
                }
            }
        }
        if let Some(types) = &unit.export_types {
            for n in types {
                if unit.private.contains(n) {
                    return Err(CompileError::new(
                        "E144",
                        1,
                        1,
                        format!(
                            "包「{}」的 [导出] 类型 列了私有声明「{}」；私有类型不能导出",
                            unit.name, n
                        ),
                    ));
                }
                if !unit.classes.contains(n) && !unit.enums.contains(n) {
                    return Err(CompileError::new(
                        "E125",
                        1,
                        1,
                        format!(
                            "包「{}」的 [导出] 类型 列了「{}」，但它的顶层没有这个类或枚举",
                            unit.name, n
                        ),
                    ));
                }
            }
        }
        units.push(unit);
    }
    let root_loaded = load_package(&tree.root.dir, &tree.root.manifest)?;
    let mut root_unit = Unit::new(
        tree.root.manifest.name.clone(),
        true,
        root_loaded.stmts,
        None,
        None,
        entry_display(&tree.root),
    );
    root_unit.files = root_loaded.files;
    root_unit.stmt_files = root_loaded.stmt_files;
    units.push(root_unit);

    let native_union = check_native(&tree)?;

    let merged = pack_merge::merge(&mut units)?;
    let mut imports: HashSet<String> = HashSet::new();
    pack_merge::collect_imports(&merged.stmts, &mut imports);
    for m in &imports {
        // 标准库模块（LI018）不需要写进 [包] 原生。
        if stdlib_spec::module(m).is_some() {
            continue;
        }
        if !native_union.contains(m) {
            return Err(CompileError::new(
                "E129",
                1,
                1,
                format!(
                    "源码里 `导入 {}`，但所有包的 [包] 原生 都没声明这张表",
                    m
                ),
            )
            .with_hint(format!(
                "在需要它的包的 砾包.toml 里写：原生 = [\"{}\"]",
                m
            )));
        }
    }

    // LI078：包级按板门禁。板范围 = 所有包（含依赖）`目标板` 声明的交集；
    // 谁都没声明 = 不限定。`--板` 必须落在交集里，否则直接拒绝。
    // 只查原生模块：标准库与 VM 内的 `任务` 与板无关。排序后再报，保证同一份包错误稳定。
    let all_pkgs = tree.deps.iter().chain(std::iter::once(&tree.root));
    let mut allowed: Option<Vec<&'static str>> = None;
    for pkg in tree.deps.iter().chain(std::iter::once(&tree.root)) {
        let decl = &pkg.manifest.target_boards;
        if decl.is_empty() {
            continue;
        }
        let this: Vec<&'static str> = native_spec::BOARDS
            .iter()
            .map(|b| b.id)
            .filter(|id| decl.iter().any(|d| d == id))
            .collect();
        allowed = Some(match allowed {
            None => this,
            Some(prev) => prev.into_iter().filter(|id| this.contains(id)).collect(),
        });
    }
    if let Some(v) = &allowed {
        if v.is_empty() {
            return Err(usage_err(
                "各包声明的 目标板 没有交集——这棵包树在任何一块板上都跑不全；先改 砾包.toml 的 目标板",
            ));
        }
    }
    let allowed = allowed.unwrap_or_default();
    let mut boards_to_check: Vec<&str> = Vec::new();
    if let Some(board) = opts.board.as_deref() {
        if !allowed.is_empty() && !allowed.contains(&board) {
            let blocker = all_pkgs
                .clone()
                .find(|p| {
                    !p.manifest.target_boards.is_empty()
                        && !p.manifest.target_boards.iter().any(|d| d == board)
                })
                .map(|p| p.manifest.name.clone())
                .unwrap_or_else(|| tree.root.manifest.name.clone());
            return Err(usage_err(format!(
                "包「{}」的 目标板 不含「{}」（全部声明取交集：{}）；改清单或去掉 --板",
                blocker,
                board,
                allowed.join("、")
            )));
        }
        boards_to_check.push(board);
    } else {
        boards_to_check.extend(allowed.iter().map(|s| *s));
    }
    let mut imported: Vec<&str> = imports.iter().map(|s| s.as_str()).collect();
    imported.sort();
    for board in boards_to_check {
        for m in &imported {
            if stdlib_spec::module(m).is_some() || *m == vm_spec::TASK_MODULE {
                continue;
            }
            if native_spec::module_supported_on(m, board) {
                continue;
            }
            let shown = native_spec::board_name(board).unwrap_or(board);
            return Err(CompileError::new(
                "E154",
                1,
                1,
                format!(
                    "包「{}」不能在「{}」上运行：模块「{}」不可用",
                    tree.root.manifest.name, shown, m
                ),
            )
            .with_hint(format!(
                "这块板支持：{}；如果包只面向部分板，把砾包.toml 的 目标板 改成实际支持的板",
                native_spec::supported_module_names(board)
            )));
        }
    }

    let prog = codegen::compile(
        &merged.stmts,
        merged.files.clone(),
        &merged.spans,
        opts.no_assert,
        opts.strict_type,
        opts.super_ops,
        None,
    )?;

    let class_fields = pack_merge::class_field_counts(&merged.stmts);
    let heap = pack_merge::heap_estimate(&merged.stmts, &class_fields);
    let budget = tree.root.manifest.heap_budget as u64;
    if heap * 100 > budget * HEAP_USE_PERCENT {
        return Err(CompileError::new(
            "E130",
            1,
            1,
            format!(
                "静态堆下界 {} B 超过预算 {} B 的 {}%（{} B）；请减少容器字面量/实例，或调大 [包] 堆预算",
                heap,
                budget,
                HEAP_USE_PERCENT,
                budget * HEAP_USE_PERCENT / 100
            ),
        ));
    }

    let enc = writer::write(&prog, !opts.strip_debug)?;
    // 上限守的是进芯片的体积：调试段在烧录前会被剥掉，不计入。
    let limit = tree.root.manifest.bytecode_limit.min(65535);
    if enc.base_len > limit {
        return Err(CompileError::new(
            "E130",
            1,
            1,
            format!(
                "打包后 .jmb 为 {} B（剥离调试段后），超过 [包] 字节码上限 {} B",
                enc.base_len, limit
            ),
        ));
    }

    let stem = format!(
        "{}-{}",
        tree.root.manifest.name,
        ver_text(&tree.root.manifest.version)
    );
    let out_path = opts.out.clone().unwrap_or_else(|| {
        if opts.archive {
            opts.dir.join(format!("{}.zip", stem))
        } else {
            opts.dir.join(format!("{}.jmb", tree.root.manifest.name))
        }
    });
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                usage_err(format!("建不了目录 {}：{}", parent.display(), e))
            })?;
        }
    }
    if opts.archive {
        let pkg_toml = std::fs::read(opts.dir.join(MANIFEST_NAME_LOCAL)).map_err(|e| {
            usage_err(format!("读不了 {}：{}", MANIFEST_NAME_LOCAL, e))
        })?;
        let product = format!("{}.jmb", tree.root.manifest.name);
        let list = list_text(&tree.root.manifest, &product, &enc.bytes);
        let iface = read_optional(&opts.dir, IFACE_NAME);
        let bytes = archive_bytes(
            &tree.root.manifest,
            &product,
            &enc.bytes,
            &pkg_toml,
            iface.as_deref(),
        );
        std::fs::write(&out_path, bytes)
            .map_err(|e| usage_err(format!("写不了 {}：{}", out_path.display(), e)))?;
        // 清单与产物同时落一份到输出目录：`micc verify <包目录>` 与归档走同一份元数据。
        write_list_beside(&out_path, &list)?;
        let beside = out_path.parent().unwrap_or_else(|| Path::new(".")).join(&product);
        std::fs::write(&beside, &enc.bytes)
            .map_err(|e| usage_err(format!("写不了 {}：{}", beside.display(), e)))?;
    } else {
        std::fs::write(&out_path, &enc.bytes)
            .map_err(|e| usage_err(format!("写不了 {}：{}", out_path.display(), e)))?;
    }

    println!(
        "打包完成：{} {}（{}）",
        tree.root.manifest.name,
        tree.root.manifest.version,
        if opts.offline { "离线" } else { "在线" }
    );
    if tree.deps.is_empty() {
        println!("  依赖：无");
    } else {
        let list = tree
            .deps
            .iter()
            .map(|d| format!("{} {}", d.manifest.name, d.manifest.version))
            .collect::<Vec<_>>()
            .join("、");
        println!("  依赖：{}（共 {} 个，源码级合并）", list, tree.deps.len());
    }
    println!(
        "  名字表：{} / 255　常量：{} / 255　函数：{} / 255　类：{} / 255",
        prog.names.len(),
        prog.consts.len(),
        prog.codes.len(),
        prog.classes.len()
    );
    if enc.debug_len > 0 {
        println!(
            "  字节码：{} B（剥离调试段后 {} B，上限 {} B；调试段另计 {} B）",
            enc.bytes.len(),
            enc.base_len,
            limit,
            enc.debug_len
        );
    } else {
        println!("  字节码：{} B（无调试段，上限 {} B）", enc.bytes.len(), limit);
    }
    println!(
        "  堆下界估计：{} B（预算 {} B，允许 {} B）",
        heap,
        budget,
        budget * HEAP_USE_PERCENT / 100
    );
    if native_union.is_empty() {
        println!("  原生并集：无");
    } else {
        let mut v = native_union.iter().cloned().collect::<Vec<_>>();
        v.sort();
        println!("  原生并集：{}", v.join("、"));
    }
    if opts.archive {
        println!(
            "  归档：{}（{} + {}.jmb + {}）",
            out_path.display(),
            MANIFEST_NAME_LOCAL,
            tree.root.manifest.name,
            LIST_NAME
        );
    } else {
        println!("  输出：{}", out_path.display());
    }
    Ok(())
}

/// 版本的 `主.次.修订` 文本（`Version` 本身只有三段整数）。
fn ver_text(v: &pack_manifest::Version) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// 校验 `micc verify`：包目录或归档。目录模式读三件同名文件，归档模式解 ZIP。
pub fn cmd_verify(args: &[String]) -> i32 {
    match do_verify(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn do_verify(args: &[String]) -> Result<()> {
    if args.len() != 1 {
        return Err(usage_err("用法：micc verify <包目录|归档.zip>"));
    }
    let path = Path::new(&args[0]);
    let entries = if path.is_dir() {
        dir_entries(path)?
    } else {
        let bytes = std::fs::read(path)
            .map_err(|e| usage_err(format!("读不了 {}：{}", path.display(), e)))?;
        zip::read(&bytes).map_err(|m| e137(format!("{}：{}", path.display(), m)))?
    };
    println!("{}", verify_entries(&entries)?);
    Ok(())
}

/// 把包目录读成「归档条目」形状，复用同一套校验。
fn dir_entries(dir: &Path) -> Result<Vec<zip::Entry>> {
    let manifest = pack_manifest::Manifest::load(dir)?;
    let mut out = Vec::new();
    let pkg = std::fs::read(dir.join(MANIFEST_NAME_LOCAL))
        .map_err(|e| usage_err(format!("读不了 {}：{}", MANIFEST_NAME_LOCAL, e)))?;
    out.push(zip::Entry {
        name: MANIFEST_NAME_LOCAL.to_string(),
        data: pkg,
    });
    let list = dir.join(LIST_NAME);
    if !list.is_file() {
        return Err(e137(format!(
            "{} 下没有 {}；这不是归档包，先运行 micc pack --归档",
            dir.display(),
            LIST_NAME
        )));
    }
    out.push(zip::Entry {
        name: LIST_NAME.to_string(),
        data: std::fs::read(&list)
            .map_err(|e| usage_err(format!("读不了 {}：{}", list.display(), e)))?,
    });
    let product = manifest
        .product
        .clone()
        .unwrap_or_else(|| format!("{}.jmb", manifest.name));
    let ppath = dir.join(&product);
    if !ppath.is_file() {
        return Err(e137(format!("包里没有产物 {}", ppath.display())));
    }
    out.push(zip::Entry {
        name: product,
        data: std::fs::read(&ppath)
            .map_err(|e| usage_err(format!("读不了 {}：{}", ppath.display(), e)))?,
    });
    if let Some(iface) = read_optional(dir, IFACE_NAME) {
        out.push(zip::Entry {
            name: IFACE_NAME.to_string(),
            data: iface,
        });
    }
    Ok(out)
}

fn verify_entries(entries: &[zip::Entry]) -> Result<String> {
    let find = |n: &str| entries.iter().find(|e| e.name == n).map(|e| e.data.as_slice());
    let toml = find(MANIFEST_NAME_LOCAL).ok_or_else(|| e137("归档里没有 砾包.toml"))?;
    let toml_text = std::str::from_utf8(toml).map_err(|_| e137("砾包.toml 不是 UTF-8 文本"))?;
    let toml_text = toml_text.strip_prefix('\u{feff}').unwrap_or(toml_text);
    let m = pack_manifest::parse_manifest(Path::new(MANIFEST_NAME_LOCAL), toml_text)?;

    let list = match find(LIST_NAME) {
        Some(v) => v,
        None => {
            if entries.iter().any(|e| e.name.ends_with(".jsh")) {
                return Err(e137(
                    "这是源码归档（只有 .jsh，没有 清单.toml）；用 micc install 安装，或解包后直接使用",
                ));
            }
            return Err(e137("归档里没有 清单.toml"));
        }
    };
    let list_text = std::str::from_utf8(list).map_err(|_| e137("清单.toml 不是 UTF-8 文本"))?;
    let list_text = list_text.strip_prefix('\u{feff}').unwrap_or(list_text);
    let kv = kv_parse(list_text)?;

    let list_ver = kv_get(&kv, "清单版本")?;
    if list_ver != "1" {
        return Err(e137(format!("清单版本 只认 1，实测 {}", list_ver)));
    }
    let name = kv_get(&kv, "包")?;
    if name != m.name {
        return Err(e137(format!(
            "清单写的包名是「{}」，砾包.toml 是「{}」",
            name, m.name
        )));
    }
    let version = kv_get(&kv, "版本")?;
    let mver = ver_text(&m.version);
    if version != mver {
        return Err(e137(format!(
            "清单写的版本是「{}」，砾包.toml 是「{}」",
            version, mver
        )));
    }

    let product = kv_get(&kv, "产物")?;
    let expect_product = m
        .product
        .clone()
        .unwrap_or_else(|| format!("{}.jmb", m.name));
    if product != expect_product {
        return Err(e137(format!(
            "清单写的产物是「{}」，按包规范应为「{}」",
            product, expect_product
        )));
    }
    let data = find(&product)
        .ok_or_else(|| e137(format!("归档里没有产物「{}」", product)))?;

    let size = kv_get(&kv, "产物大小")?;
    let size: usize = size
        .parse()
        .map_err(|_| e137(format!("产物大小 不是整数：{}", size)))?;
    if data.len() != size {
        return Err(e137(format!(
            "产物大小不符：清单 {} B，实际 {} B",
            size,
            data.len()
        )));
    }

    let sum = kv_get(&kv, "产物校验")?;
    let actual = fnv1a64(data);
    if sum != actual {
        return Err(e137(format!(
            "产物校验不符：清单 {}，实际 {}（文件被改过或归档损坏）",
            sum, actual
        )));
    }

    let ver_text = kv_get(&kv, "字节码版本")?;
    let ver: u8 = ver_text
        .parse()
        .map_err(|_| e137(format!("字节码版本 不是整数：{}", ver_text)))?;
    let Some(real) = jmb_version(data) else {
        return Err(e137(format!("产物「{}」不是 .jmb（魔数不符）", product)));
    };
    if real != ver || real != writer::VERSION {
        return Err(e137(format!(
            "字节码版本不符：清单 {}，产物 {}，当前编译器 {}",
            ver,
            real,
            writer::VERSION
        )));
    }

    let abi_text = kv_get(&kv, "原生ABI")?;
    let abi: u8 = abi_text
        .parse()
        .map_err(|_| e137(format!("原生ABI 不是整数：{}", abi_text)))?;
    if abi != m.native_abi || abi != native_spec::NATIVE_ABI_VERSION {
        return Err(CompileError::new(
            "E129",
            1,
            1,
            format!(
                "原生ABI 不一致：清单 v{}，砾包 v{}，编译器 v{}；ABI v2 要求重新打包（原生ABI = {}）",
                abi,
                m.native_abi,
                native_spec::NATIVE_ABI_VERSION,
                native_spec::NATIVE_ABI_VERSION
            ),
        ));
    }

    let dbg_text = kv_get(&kv, "调试段")?;
    let expect_dbg = match dbg_text.as_str() {
        "true" | "真" => true,
        "false" | "假" => false,
        other => return Err(e137(format!("调试段 只认 true/false，实测 {}", other))),
    };
    if has_debug(data) != expect_dbg {
        return Err(e137(format!(
            "调试段标记不符：清单 {}，产物 {}",
            expect_dbg,
            has_debug(data)
        )));
    }

    // 接口清单（可选）：导出函数的参数个数必须与产物代码表一致。
    if let Some(iface) = find(IFACE_NAME) {
        let text = std::str::from_utf8(iface).map_err(|_| e137("接口.toml 不是 UTF-8 文本"))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let (ikv, funcs, iclasses, _ienums) = parse_iface(text)?;
        let iver = kv_get(&ikv, "接口版本")?;
        if iver != "1" {
            return Err(e137(format!("接口版本 只认 1，实测 {}", iver)));
        }
        let iname = kv_get(&ikv, "包")?;
        if iname != m.name {
            return Err(e137(format!(
                "接口写的包名是「{}」，砾包.toml 是「{}」",
                iname, m.name
            )));
        }
        let iver_text = kv_get(&ikv, "版本")?;
        if iver_text != mver {
            return Err(e137(format!(
                "接口写的版本是「{}」，砾包.toml 是「{}」",
                iver_text, mver
            )));
        }
        let iabi: u8 = kv_get(&ikv, "原生ABI")?
            .parse()
            .map_err(|_| e137("接口的 原生ABI 不是整数"))?;
        if iabi != abi {
            return Err(e137(format!(
                "接口的原生ABI v{} 与清单 v{} 不一致",
                iabi, abi
            )));
        }
        let img = crate::debug::parse(data)
            .map_err(|msg| e137(format!("产物无法解析为 JMB：{}", msg)))?;
        for (name, arity) in &funcs {
            match img.codes.iter().find(|c| c.name == *name) {
                None => {
                    return Err(e137(format!(
                        "接口列了函数「{}」，但产物里没有这个代码对象",
                        name
                    )))
                }
                Some(c) if c.nparams != *arity => {
                    return Err(e137(format!(
                        "函数「{}」参数个数不符：接口 {}，产物 {}",
                        name, arity, c.nparams
                    )))
                }
                _ => {}
            }
        }
        // 类：名字必须在类表里，字段与方法的参数个数要能对上。
        for c in &iclasses {
            let Some(ce) = img.classes.iter().find(|x| x.name == c.name) else {
                return Err(e137(format!(
                    "接口列了类「{}」，但产物类表里没有这个类",
                    c.name
                )));
            };
            for f in &c.fields {
                if !ce.fields.iter().any(|x| x == f) {
                    return Err(e137(format!(
                        "类「{}」的字段「{}」在产物里不存在",
                        c.name, f
                    )));
                }
            }
            for (name, arity) in &c.methods {
                let code_idx = if name == "初始化" {
                    ce.init_code
                } else {
                    match ce.methods.iter().find(|(n, _)| n == name) {
                        Some((_, ci)) => *ci,
                        None => {
                            return Err(e137(format!(
                                "类「{}」的方法「{}」在产物里不存在",
                                c.name, name
                            )))
                        }
                    }
                };
                let nparams = img
                    .codes
                    .get(code_idx as usize)
                    .map(|x| x.nparams)
                    .unwrap_or(0);
                if nparams as u16 != *arity as u16 + 1 {
                    return Err(e137(format!(
                        "类「{}」的方法「{}」参数个数不符：接口 {}，产物 {}",
                        c.name,
                        name,
                        arity,
                        nparams.saturating_sub(1)
                    )));
                }
            }
        }
    }

    let kind = if m.product.is_some() { "二进制包" } else { "源码包" };
    Ok(format!(
        "校验通过：{} {}（{}，产物 {} {} B，{}，调试段：{}）",
        m.name,
        mver,
        kind,
        product,
        data.len(),
        actual,
        if expect_dbg { "有" } else { "无" }
    ))
}

fn e137(msg: impl Into<String>) -> CompileError {
    CompileError::new("E137", 1, 1, msg)
}

fn kv_get(kv: &[(String, String)], key: &str) -> Result<String> {
    kv.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .ok_or_else(|| e137(format!("清单缺字段「{}」", key)))
}

/// 清单的极简解析：只认 `键 = 值`，忽略注释与空行，不允许表头与重复键。
fn kv_parse(text: &str) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = pack_manifest::strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            return Err(e137(format!("清单第 {} 行出现了表头，清单只用 键 = 值", idx + 1)));
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(e137(format!("清单第 {} 行不是 键 = 值", idx + 1)));
        };
        let key = k.trim().to_string();
        let raw_v = v.trim();
        let val = if raw_v.len() >= 2 && raw_v.starts_with('"') && raw_v.ends_with('"') {
            raw_v[1..raw_v.len() - 1].to_string()
        } else {
            raw_v.to_string()
        };
        if key.is_empty() || val.is_empty() {
            return Err(e137(format!("清单第 {} 行的键或值为空", idx + 1)));
        }
        if out.iter().any(|(a, _)| *a == key) {
            return Err(e137(format!("清单字段「{}」重复", key)));
        }
        out.push((key, val));
    }
    Ok(out)
}

/// JMB 头：魔数 + 格式版本。不是 `.jmb` 时返回 `None`。
fn jmb_version(bytes: &[u8]) -> Option<u8> {
    if bytes.len() < 6 || &bytes[0..4] != &writer::MAGIC {
        return None;
    }
    Some(bytes[4])
}

/// `p5.bit0`：带尾部调试段。
fn has_debug(bytes: &[u8]) -> bool {
    bytes.len() > 5 && bytes[5] & 1 != 0
}

/// FNV-1a 64，与锁文件/索引里的 `校验` 同一种格式（非加密，只用来发现变化）。
fn fnv1a64(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a64:{:016x}", h)
}

fn list_text(m: &pack_manifest::Manifest, product: &str, bytes: &[u8]) -> String {
    format!(
        "# 本文件由 micc pack --归档 生成，不要手改\n\
         清单版本 = 1\n\
         包 = \"{}\"\n\
         版本 = \"{}\"\n\
         字节码版本 = {}\n\
         原生ABI = {}\n\
         产物 = \"{}\"\n\
         产物大小 = {}\n\
         产物校验 = \"{}\"\n\
         调试段 = {}\n",
        m.name,
        ver_text(&m.version),
        jmb_version(bytes).unwrap_or(0),
        m.native_abi,
        product,
        bytes.len(),
        fnv1a64(bytes),
        has_debug(bytes)
    )
}

fn archive_bytes(
    m: &pack_manifest::Manifest,
    product: &str,
    bytes: &[u8],
    pkg_toml: &[u8],
    iface: Option<&[u8]>,
) -> Vec<u8> {
    let mut entries = vec![
        zip::Entry {
            name: MANIFEST_NAME_LOCAL.to_string(),
            data: pkg_toml.to_vec(),
        },
        zip::Entry {
            name: product.to_string(),
            data: bytes.to_vec(),
        },
        zip::Entry {
            name: LIST_NAME.to_string(),
            data: list_text(m, product, bytes).into_bytes(),
        },
    ];
    if let Some(data) = iface {
        entries.push(zip::Entry {
            name: IFACE_NAME.to_string(),
            data: data.to_vec(),
        });
    }
    zip::write(&entries)
}

/// 目录里的可选文件：不存在返回 `None`。
fn read_optional(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let p = dir.join(name);
    if p.is_file() {
        std::fs::read(p).ok()
    } else {
        None
    }
}

/// 递归收集包目录里的 `.jsh`（相对路径，统一用 `/`）；跳过 `.砾/.git/build/...`。
fn collect_jsh(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    let rd = std::fs::read_dir(dir)
        .map_err(|e| usage_err(format!("读不了目录 {}：{}", dir.display(), e)))?;
    for ent in rd.flatten() {
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if p.is_dir() {
            if pack_resolve::skip_dir(&name) {
                continue;
            }
            collect_jsh(base, &p, out)?;
        } else if p.extension().map(|x| x == "jsh").unwrap_or(false) {
            let rel = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

/// 源码归档（`pack --源码`）：只收 `砾包.toml` 与本包的 `.jsh`，供 `micc install` 解包后按目录哈希校验。
/// 不含 `.jmb`、`清单.toml`、`.zip` 等生成物，保证归档内容与 `micc hash --目录` 的口径一致。
///
/// 这是归档格式的唯一实现，`pack --源码` 与 `micc publish` 都调它。返回归档里的 `.jsh` 名（已排序）。
pub fn build_source_archive(
    dir: &Path,
    m: &pack_manifest::Manifest,
    out_path: &Path,
) -> Result<Vec<String>> {
    if m.product.is_some() {
        return Err(usage_err(format!(
            "「{}」是二进制包，没有源码可归档；用 pack --归档 分发产物",
            m.name
        )));
    }
    let mut names: Vec<String> = Vec::new();
    collect_jsh(dir, dir, &mut names)?;
    names.sort();
    let entry_rel = m.entry.replace('\\', "/");
    if !names.iter().any(|n| n == &entry_rel) {
        return Err(usage_err(format!(
            "入口 {} 不在包目录里；源码归档必须先有入口源码",
            m.entry
        )));
    }

    let pkg_toml = std::fs::read(dir.join(MANIFEST_NAME_LOCAL))
        .map_err(|e| usage_err(format!("读不了 {}：{}", MANIFEST_NAME_LOCAL, e)))?;
    let mut entries = vec![zip::Entry {
        name: MANIFEST_NAME_LOCAL.to_string(),
        data: pkg_toml,
    }];
    for n in &names {
        let data = std::fs::read(dir.join(n))
            .map_err(|e| usage_err(format!("读不了 {}：{}", n, e)))?;
        entries.push(zip::Entry {
            name: n.clone(),
            data,
        });
    }

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| usage_err(format!("建不了目录 {}：{}", parent.display(), e)))?;
        }
    }
    std::fs::write(out_path, zip::write(&entries))
        .map_err(|e| usage_err(format!("写不了 {}：{}", out_path.display(), e)))?;
    Ok(names)
}

fn pack_source_archive(opts: &Opts, tree: &Tree) -> Result<()> {
    let m = &tree.root.manifest;
    let out_path = opts.out.clone().unwrap_or_else(|| {
        opts.dir.join(format!(
            "{}-{}-源码.zip",
            m.name,
            ver_text(&m.version)
        ))
    });
    let names = build_source_archive(&opts.dir, m, &out_path)?;
    println!(
        "源码归档完成：{} {} → {}（{} + {} 个 .jsh）",
        m.name,
        ver_text(&m.version),
        out_path.display(),
        MANIFEST_NAME_LOCAL,
        names.len()
    );
    println!("  提示：索引里的 校验 用 micc hash --目录 对本包目录取，解包后须一致");
    Ok(())
}

/// 二进制包（`[包] 产物 = "x.jmb"`）：没有源码，只校验产物并可选归档。
fn pack_binary(opts: &Opts, tree: &Tree, product: &str) -> Result<()> {
    let m = &tree.root.manifest;
    if !m.deps.is_empty() {
        return Err(usage_err(format!(
            "二进制包「{}」不能再声明依赖；跨包组合请用源码包",
            m.name
        )));
    }
    if m.native_abi != native_spec::NATIVE_ABI_VERSION {
        return Err(CompileError::new(
            "E129",
            1,
            1,
            format!(
                "包「{}」要求 Native ABI v{}，当前编译器是 v{}；ABI v2 要求重新打包（原生ABI = {}）",
                m.name,
                m.native_abi,
                native_spec::NATIVE_ABI_VERSION,
                native_spec::NATIVE_ABI_VERSION
            ),
        ));
    }
    let path = opts.dir.join(product);
    let bytes = std::fs::read(&path)
        .map_err(|e| usage_err(format!("读不了产物 {}：{}", path.display(), e)))?;
    let Some(real) = jmb_version(&bytes) else {
        return Err(e137(format!("产物 {} 不是 .jmb（魔数不符）", path.display())));
    };
    if real != writer::VERSION {
        return Err(e137(format!(
            "产物 {} 的字节码版本是 v{}，当前编译器只认 v{}",
            path.display(),
            real,
            writer::VERSION
        )));
    }
    if !opts.archive {
        return Err(usage_err(format!(
            "「{}」是二进制包（[包] 产物 = {}），没有源码可编译；加 --归档 产出分发件，或用 micc verify 校验",
            m.name, product
        )));
    }
    let pkg_toml = std::fs::read(opts.dir.join(MANIFEST_NAME_LOCAL))
        .map_err(|e| usage_err(format!("读不了 {}：{}", MANIFEST_NAME_LOCAL, e)))?;
    let out_path = opts.out.clone().unwrap_or_else(|| {
        opts.dir
            .join(format!("{}-{}.zip", m.name, ver_text(&m.version)))
    });
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| usage_err(format!("建不了目录 {}：{}", parent.display(), e)))?;
        }
    }
    let iface = read_optional(&opts.dir, IFACE_NAME);
    let data = archive_bytes(m, product, &bytes, &pkg_toml, iface.as_deref());
    std::fs::write(&out_path, data)
        .map_err(|e| usage_err(format!("写不了 {}：{}", out_path.display(), e)))?;
    write_list_beside(&out_path, &list_text(m, product, &bytes))?;
    println!("归档完成：{} {}（二进制包）", m.name, ver_text(&m.version));
    println!("  产物：{} {} B", product, bytes.len());
    println!("  归档：{}", out_path.display());
    Ok(())
}

/// 清单同时写一份到归档所在目录，供 `micc verify <包目录>` 使用。
fn write_list_beside(archive: &Path, text: &str) -> Result<()> {
    let dir = archive.parent().unwrap_or_else(|| Path::new("."));
    let p = dir.join(LIST_NAME);
    std::fs::write(&p, text)
        .map_err(|e| usage_err(format!("写不了 {}：{}", p.display(), e)))
}

/// 接口清单的文件名（与 `清单.toml` 并列，可随包分发）。
const IFACE_NAME: &str = "接口.toml";

/// `micc interface`：把源码包的导出函数写成接口清单（名字 = 参数个数）。
/// 只读入口源码的 AST，不编译、不解析依赖；产物侧的真实参数个数由 `micc verify` 对照 JMB 代码表。
pub fn cmd_interface(args: &[String]) -> i32 {
    match do_interface(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn do_interface(args: &[String]) -> Result<()> {
    let mut dir = PathBuf::from(".");
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--目录" | "--dir" => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--目录 后面要跟包目录"));
                }
                dir = PathBuf::from(&args[i]);
            }
            "-o" | "--输出" | "--out" => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("-o 后面要跟输出文件"));
                }
                out = Some(PathBuf::from(&args[i]));
            }
            other => return Err(usage_err(format!("不认识的参数：{}", other))),
        }
        i += 1;
    }
    if !dir.is_dir() {
        return Err(usage_err(format!("包目录不存在：{}", dir.display())));
    }
    let data = build_interface(&dir)?;
    let text = interface_text(&data);
    let path = out.unwrap_or_else(|| dir.join(IFACE_NAME));
    std::fs::write(&path, text)
        .map_err(|e| usage_err(format!("写不了 {}：{}", path.display(), e)))?;
    println!(
        "接口清单：{} {} → {}（函数 {} 个，类 {} 个，枚举 {} 个）",
        data.name,
        data.version,
        path.display(),
        data.funcs.len(),
        data.classes.len(),
        data.enums.len()
    );
    Ok(())
}

/// `micc interface` / `micc doc` / `micc publish` 共用的接口数据。
pub(crate) struct InterfaceData {
    pub name: String,
    pub version: String,
    pub native_abi: u8,
    pub bytecode_version: u8,
    pub native_mods: Vec<String>,
    pub funcs: Vec<(String, usize)>,
    pub classes: Vec<InterfaceClass>,
    pub enums: Vec<InterfaceEnum>,
}

pub(crate) struct InterfaceClass {
    pub name: String,
    pub fields: Vec<String>,
    pub methods: Vec<(String, usize)>,
}

pub(crate) struct InterfaceEnum {
    pub name: String,
    pub members: Vec<String>,
}

/// 从源码包的入口与子模块收集公开函数/类/枚举（不编译）。
pub(crate) fn build_interface(dir: &Path) -> Result<InterfaceData> {
    let m = pack_manifest::Manifest::load(dir)?;
    if m.product.is_some() {
        return Err(usage_err(format!(
            "「{}」是二进制包（没有源码），接口清单应从源码包生成",
            m.name
        )));
    }
    // 入口 + 包内子模块一起看，导出函数可以定义在子模块里。
    let stmts = load_package(dir, &m)?.stmts;

    let mut funcs: Vec<(String, usize)> = Vec::new();
    let mut classes: Vec<InterfaceClass> = Vec::new();
    let mut enums: Vec<InterfaceEnum> = Vec::new();
    let mut private: HashSet<String> = HashSet::new();
    for s in &stmts {
        match &s.kind {
            crate::ast::StmtKind::FuncDef { name, params, .. } => {
                funcs.push((name.clone(), params.len()));
                if s.is_private {
                    private.insert(name.clone());
                }
            }
            crate::ast::StmtKind::Class(c) => {
                let fields = c.fields.iter().map(|(n, _)| n.clone()).collect();
                let methods = c
                    .methods
                    .iter()
                    .map(|md| (md.name.clone(), md.params.len()))
                    .collect();
                classes.push(InterfaceClass {
                    name: c.name.clone(),
                    fields,
                    methods,
                });
                if s.is_private {
                    private.insert(c.name.clone());
                }
            }
            crate::ast::StmtKind::Enum(e) => {
                enums.push(InterfaceEnum {
                    name: e.name.clone(),
                    members: e.members.iter().map(|m| m.name.clone()).collect(),
                });
                if s.is_private {
                    private.insert(e.name.clone());
                }
            }
            _ => {}
        }
    }
    // 私有声明不导出；有 [导出] 时再按清单过滤。
    funcs.retain(|(n, _)| {
        !private.contains(n) && m.exports.as_ref().map(|e| e.contains(n)).unwrap_or(true)
    });
    classes.retain(|c| {
        !private.contains(&c.name)
            && m.export_types
                .as_ref()
                .map(|t| t.contains(&c.name))
                .unwrap_or(true)
    });
    enums.retain(|e| {
        !private.contains(&e.name)
            && m.export_types
                .as_ref()
                .map(|t| t.contains(&e.name))
                .unwrap_or(true)
    });
    funcs.sort_by(|a, b| a.0.cmp(&b.0));
    classes.sort_by(|a, b| a.name.cmp(&b.name));
    enums.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(InterfaceData {
        name: m.name,
        version: ver_text(&m.version),
        native_abi: m.native_abi,
        bytecode_version: writer::VERSION,
        native_mods: m.native_mods,
        funcs,
        classes,
        enums,
    })
}

/// 接口清单文本（`micc interface` 输出；`micc doc` 用它检查漂移）。
pub(crate) fn interface_text(data: &InterfaceData) -> String {
    let mut text = String::new();
    text.push_str("# 本文件由 micc interface 生成，不要手改\n");
    text.push_str("接口版本 = 1\n");
    text.push_str(&format!("包 = \"{}\"\n", data.name));
    text.push_str(&format!("版本 = \"{}\"\n", data.version));
    text.push_str(&format!("原生ABI = {}\n", data.native_abi));
    text.push_str(&format!("字节码版本 = {}\n", data.bytecode_version));
    text.push_str("\n[函数]\n");
    for (n, k) in &data.funcs {
        text.push_str(&format!("{} = {}\n", n, k));
    }
    for class in &data.classes {
        text.push_str(&format!("\n[类.{}]\n", class.name));
        text.push_str(&format!("字段 = {}\n", iface_array(&class.fields)));
        let ms: Vec<String> = class
            .methods
            .iter()
            .map(|(n, k)| format!("{}/{}", n, k))
            .collect();
        text.push_str(&format!("方法 = {}\n", iface_array(&ms)));
    }
    for e in &data.enums {
        text.push_str(&format!("\n[枚举.{}]\n", e.name));
        text.push_str(&format!("成员 = {}\n", iface_array(&e.members)));
    }
    text
}

/// 接口里的字符串数组：`["a", "b"]`（空数组写 `[]`）。
fn iface_array(items: &[String]) -> String {
    let list = items
        .iter()
        .map(|s| format!("\"{}\"", s))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{}]", list)
}

/// 接口里的类：只存名字、字段值与方法签名（名字 + 源码参数个数）。
struct IfaceClass {
    name: String,
    fields: Vec<String>,
    methods: Vec<(String, u8)>,
}

/// 接口里的枚举：只存名字与成员列表。
struct IfaceEnum {
    name: String,
    members: Vec<String>,
}

/// 解析接口清单：头部键值 + `[函数]` 段（名字 = 参数个数）。
type IfaceParsed = (
    Vec<(String, String)>,
    Vec<(String, u8)>,
    Vec<IfaceClass>,
    Vec<IfaceEnum>,
);

fn parse_iface(text: &str) -> Result<IfaceParsed> {
    let mut kv: Vec<(String, String)> = Vec::new();
    let mut funcs: Vec<(String, u8)> = Vec::new();
    let mut classes: Vec<IfaceClass> = Vec::new();
    let mut enums: Vec<IfaceEnum> = Vec::new();
    enum Sec {
        Head,
        Fn,
        Class(usize),
        Enum(usize),
    }
    let mut section = Sec::Head;
    for (idx, raw) in text.lines().enumerate() {
        let line = pack_manifest::strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
                return Err(e137(format!("接口第 {} 行的表头缺少右方括号", idx + 1)));
            };
            let inner = inner.trim();
            section = if inner == "函数" {
                Sec::Fn
            } else if let Some(name) = inner.strip_prefix("类.") {
                if name.is_empty() {
                    return Err(e137(format!("接口第 {} 行的类名为空", idx + 1)));
                }
                classes.push(IfaceClass {
                    name: name.to_string(),
                    fields: Vec::new(),
                    methods: Vec::new(),
                });
                Sec::Class(classes.len() - 1)
            } else if let Some(name) = inner.strip_prefix("枚举.") {
                if name.is_empty() {
                    return Err(e137(format!("接口第 {} 行的枚举名为空", idx + 1)));
                }
                enums.push(IfaceEnum {
                    name: name.to_string(),
                    members: Vec::new(),
                });
                Sec::Enum(enums.len() - 1)
            } else {
                return Err(e137(format!(
                    "接口里不认识的表「{}」；只支持 [函数] / [类.名字] / [枚举.名字]",
                    inner
                )));
            };
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(e137(format!("接口第 {} 行不是 键 = 值", idx + 1)));
        };
        let key = k.trim().to_string();
        let raw_v = v.trim();
        let val = if raw_v.len() >= 2 && raw_v.starts_with('"') && raw_v.ends_with('"') {
            raw_v[1..raw_v.len() - 1].to_string()
        } else {
            raw_v.to_string()
        };
        if key.is_empty() || val.is_empty() {
            return Err(e137(format!("接口第 {} 行的键或值为空", idx + 1)));
        }
        match &mut section {
            Sec::Fn => {
                let arity: u8 = val
                    .parse()
                    .map_err(|_| e137(format!("函数「{}」的参数个数不是 0~255：{}", key, val)))?;
                if funcs.iter().any(|(n, _)| *n == key) {
                    return Err(e137(format!("接口里函数「{}」重复", key)));
                }
                funcs.push((key, arity));
            }
            Sec::Class(ci) => {
                let c = &mut classes[*ci];
                match key.as_str() {
                    "字段" => {
                        if !c.fields.is_empty() {
                            return Err(e137(format!("类「{}」的字段重复声明", c.name)));
                        }
                        c.fields = iface_list(&val, idx + 1)?;
                    }
                    "方法" => {
                        if !c.methods.is_empty() {
                            return Err(e137(format!("类「{}」的方法重复声明", c.name)));
                        }
                        for item in iface_list(&val, idx + 1)? {
                            let Some((name, arity)) = item.rsplit_once('/') else {
                                return Err(e137(format!(
                                    "类「{}」的方法「{}」要写成 名字/参数个数",
                                    c.name, item
                                )));
                            };
                            let arity: u8 = arity.parse().map_err(|_| {
                                e137(format!("方法「{}」的参数个数不是 0~255：{}", name, arity))
                            })?;
                            if c.methods.iter().any(|(n, _)| n == name) {
                                return Err(e137(format!("类「{}」的方法「{}」重复", c.name, name)));
                            }
                            c.methods.push((name.to_string(), arity));
                        }
                    }
                    other => {
                        return Err(e137(format!(
                            "类「{}」里不认识的字段「{}」；只支持 字段 / 方法",
                            c.name, other
                        )))
                    }
                }
            }
            Sec::Enum(ei) => {
                let e = &mut enums[*ei];
                if key != "成员" {
                    return Err(e137(format!(
                        "枚举「{}」里不认识的字段「{}」；只支持 成员",
                        e.name, key
                    )));
                }
                if !e.members.is_empty() {
                    return Err(e137(format!("枚举「{}」的成员重复声明", e.name)));
                }
                e.members = iface_list(&val, idx + 1)?;
            }
            Sec::Head => {
                if kv.iter().any(|(a, _)| *a == key) {
                    return Err(e137(format!("接口字段「{}」重复", key)));
                }
                kv.push((key, val));
            }
        }
    }
    Ok((kv, funcs, classes, enums))
}

/// 接口里的字符串数组：`["a", "b"]` / `[]`。
fn iface_list(raw: &str, line_no: usize) -> Result<Vec<String>> {
    let Some(body) = raw
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
    else {
        return Err(e137(format!("接口第 {} 行应为字符串数组", line_no)));
    };
    if body.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for part in body.split(',') {
        let p = part.trim();
        let p = p
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(p);
        if p.is_empty() {
            return Err(e137(format!("接口第 {} 行的数组里有空项", line_no)));
        }
        out.push(p.to_string());
    }
    Ok(out)
}

fn load_tree(opts: &Opts) -> Result<Tree> {
    if !opts.dir.is_dir() {
        return Err(usage_err(format!(
            "包目录不存在：{}",
            opts.dir.display()
        )));
    }
    if opts.offline {
        pack_resolve::resolve_offline(&opts.dir)
    } else {
        pack_resolve::resolve_online(&opts.dir)
    }
}

/// 调试表里的源文件名：尽量相对当前目录，统一用 `/`。
pub(crate) fn display_path(path: &std::path::Path) -> String {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let rel = cwd
        .as_ref()
        .and_then(|c| abs.strip_prefix(c).ok())
        .unwrap_or(&abs);
    let text = rel.to_string_lossy().replace('\\', "/");
    text.strip_prefix("//?/").unwrap_or(&text).to_string()
}

fn entry_display(pkg: &Resolved) -> String {
    display_path(&pkg.dir.join(&pkg.manifest.entry))
}

/// 包内源码加载结果：语句 + 每条语句所属的源文件下标。
struct LoadedSource {
    stmts: Vec<Stmt>,
    files: Vec<String>,
    stmt_files: Vec<u8>,
}

/// 加载一个包：入口 + `导入 子模块` 指向的包内 `.jsh`，编译期拼成一个语句表。
///
/// 解析顺序（相对当前文件所在目录，再回退包根）：
/// - `名字.jsh`
/// - `名字/主.jsh`
/// 标准库模块（文本/列表/字典）与本包 `[包] 原生` 里声明的名字仍按原来的导入语义处理；
/// 都不是、也没有对应文件时留给后续的原生并集检查（保持既有行为）。
struct PackageLoader<'a> {
    dir: &'a Path,
    manifest: &'a pack_manifest::Manifest,
    files: Vec<String>,
    ids: HashMap<PathBuf, u8>,
    loaded: HashSet<PathBuf>,
    chain: Vec<PathBuf>,
}

fn load_package(dir: &Path, manifest: &pack_manifest::Manifest) -> Result<LoadedSource> {
    let mut loader = PackageLoader {
        dir,
        manifest,
        files: Vec::new(),
        ids: HashMap::new(),
        loaded: HashSet::new(),
        chain: Vec::new(),
    };
    let mut out: Vec<(Stmt, u8)> = Vec::new();
    let entry = dir.join(&manifest.entry);
    loader.load_file(&entry, &mut out)?;
    Ok(LoadedSource {
        stmts: out.iter().map(|(s, _)| s.clone()).collect(),
        files: loader.files,
        stmt_files: out.iter().map(|(_, f)| *f).collect(),
    })
}

impl<'a> PackageLoader<'a> {
    fn load_file(&mut self, path: &Path, out: &mut Vec<(Stmt, u8)>) -> Result<()> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.chain.iter().any(|p| p == &canon) {
            return Err(self.cycle_error(&canon));
        }
        let fid = self.file_id(&canon, path)?;
        self.chain.push(canon.clone());
        self.loaded.insert(canon.clone());

        let stmts = self.parse_file(path)?;
        let cur_dir = path.parent().unwrap_or(self.dir).to_path_buf();
        for s in stmts {
            let import_name = match &s.kind {
                StmtKind::Import(n) => Some(n.clone()),
                _ => None,
            };
            if let Some(name) = import_name {
                if let Some(mp) = self.resolve_module(&cur_dir, &name) {
                    let mcanon =
                        std::fs::canonicalize(&mp).unwrap_or_else(|_| mp.clone());
                    // 还在展开链上 = 循环；展开完过 = 菱形依赖，只收一次。
                    if self.chain.iter().any(|p| p == &mcanon) {
                        return Err(self.cycle_error(&mcanon));
                    }
                    if !self.loaded.contains(&mcanon) {
                        self.load_file(&mp, out)?;
                    }
                    continue;
                }
            }
            out.push((s, fid));
        }
        self.chain.pop();
        Ok(())
    }

    fn cycle_error(&self, canon: &Path) -> CompileError {
        let mut names: Vec<String> = self.chain.iter().map(|p| display_path(p)).collect();
        names.push(display_path(canon));
        CompileError::new(
            "E112",
            1,
            1,
            format!(
                "包「{}」的模块循环导入：{}",
                self.manifest.name,
                names.join(" → ")
            ),
        )
        .with_hint("把公共部分抽成第三个模块，避免 A → B → A")
    }

    /// 包内模块解析：先当前目录，再包根；找不到就交还给原生导入流程。
    fn resolve_module(&self, cur_dir: &Path, name: &str) -> Option<PathBuf> {
        if stdlib_spec::module(name).is_some()
            || self.manifest.native_mods.iter().any(|m| m == name)
        {
            return None;
        }
        let mut cands = vec![
            cur_dir.join(format!("{}.jsh", name)),
            cur_dir.join(name).join("主.jsh"),
        ];
        if cur_dir != self.dir {
            cands.push(self.dir.join(format!("{}.jsh", name)));
            cands.push(self.dir.join(name).join("主.jsh"));
        }
        cands.into_iter().find(|p| p.is_file())
    }

    fn file_id(&mut self, canon: &Path, path: &Path) -> Result<u8> {
        if let Some(&id) = self.ids.get(canon) {
            return Ok(id);
        }
        let id = self.files.len();
        if id >= 255 {
            return Err(CompileError::new(
                "E124",
                1,
                1,
                format!("包「{}」引用的源文件超过 255 个", self.manifest.name),
            ));
        }
        self.files.push(display_path(path));
        self.ids.insert(canon.to_path_buf(), id as u8);
        Ok(id as u8)
    }

    fn parse_file(&self, path: &Path) -> Result<Vec<Stmt>> {
        let src = std::fs::read_to_string(path).map_err(|e| {
            usage_err(format!(
                "包「{}」读不了源文件 {}：{}",
                self.manifest.name,
                path.display(),
                e
            ))
        })?;
        let src = src.strip_prefix('\u{feff}').unwrap_or(&src);
        let tokens = lexer::tokenize(src)
            .map_err(|e| in_file(e, &self.manifest.name, path))?;
        let mut p = Parser::new(tokens);
        p.parse_program()
            .map_err(|e| in_file(e, &self.manifest.name, path))
    }
}

/// 源文件里的错误：前缀包名与文件名，便于定位到具体子模块。
fn in_file(mut e: CompileError, pkg: &str, path: &Path) -> CompileError {
    e.msg = format!(
        "包「{}」模块 {}：{}",
        pkg,
        display_path(path),
        e.msg
    );
    e
}


/// 校验 Native ABI 与原生模块并集。
fn check_native(tree: &Tree) -> Result<HashSet<String>> {
    let mut union: HashSet<String> = HashSet::new();
    for pkg in tree.deps.iter().chain(std::iter::once(&tree.root)) {
        let name = &pkg.manifest.name;
        if pkg.manifest.native_abi != native_spec::NATIVE_ABI_VERSION {
            return Err(CompileError::new(
                "E129",
                1,
                1,
                format!(
                    "包「{}」要求 Native ABI v{}，当前编译器/运行时是 v{}；ABI 不一致不能打包（ABI v2 要求重新打包）",
                    name,
                    pkg.manifest.native_abi,
                    native_spec::NATIVE_ABI_VERSION
                ),
            ));
        }
        for m in &pkg.manifest.native_mods {
            if native_spec::module(m).is_none() {
                return Err(CompileError::new(
                    "E129",
                    1,
                    1,
                    format!("包「{}」声明了不存在的原生模块「{}」", name, m),
                )
                .with_hint(format!("v0 可用：{}", native_spec::module_names())));
            }
            union.insert(m.clone());
        }
    }
    Ok(union)
}

fn do_install(args: &[String]) -> Result<()> {
    let opts = parse_opts(args, false, true)?;
    if !opts.dir.is_dir() {
        return Err(usage_err(format!(
            "包目录不存在：{}",
            opts.dir.display()
        )));
    }
    if opts.offline {
        let entries = pack_resolve::verify_offline(&opts.dir)?;
        println!(
            "离线校验通过：{} 个包（锁文件与缓存一致，未访问网络）",
            entries.len()
        );
        for e in entries {
            println!("  {} {}　{}", e.name, e.version, e.hash);
        }
        return Ok(());
    }

    let verify = opts.pubkey.as_ref().map(|p| crate::pack_index::VerifyKey {
        allowed_signers: p.clone(),
        identity: opts.identity.clone(),
    });
    let entries = pack_resolve::install(&opts.dir, opts.index.as_deref(), verify.as_ref())?;
    println!(
        "已安装 {} 个包到 {}",
        entries.len(),
        opts.dir.join(".砾").join("包").display()
    );
    for e in &entries {
        println!("  {} {}　{}　{}", e.name, e.version, e.source, e.hash);
    }
    println!("锁文件：{}", crate::pack_manifest::lock_path(&opts.dir).display());
    Ok(())
}
