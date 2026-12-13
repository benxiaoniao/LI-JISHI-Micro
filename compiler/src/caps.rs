//! LI072：板卡能力矩阵。
//!
//! 唯一事实来源是 [`crate::native_spec`] 里每个模块的 `support`（哪块板支持、硬边界是什么）。
//! 这里把它渲染成三份入库产物：
//!
//! - `docs/能力矩阵.md`：人看的三列对照表 + 每模块边界；
//! - `docs/板能力.md`：按板一页（LI077），每块板支持哪些模块、硬边界、缺哪些；
//! - `spec/capabilities.json`：机器读，给能力探测（LI073）、跨板矩阵回归（LI076）
//!   与按板文档（LI077）用。
//!
//! 命令：`micc --caps`（打印 Markdown）、`micc --emit-caps`（写文件）、
//! `micc --check-caps`（CI 校验不漂移，与 `--check-langcard` 同构）。

use std::path::PathBuf;

use crate::langcard::repo_root;
use crate::native_spec::{BoardSupport, BOARDS, MODULES};

const MD_PATH: &str = "docs/能力矩阵.md";
const BOARD_MD_PATH: &str = "docs/板能力.md";
const JSON_PATH: &str = "spec/capabilities.json";

fn supports(entry: &[BoardSupport], board: &str) -> Option<&'static str> {
    entry.iter().find(|s| s.board == board).map(|s| s.limits)
}

fn total_functions() -> usize {
    MODULES.iter().map(|m| m.entries.len()).sum()
}

/// 这块板支持多少个模块、多少个函数。
fn board_counts(board: &str) -> (usize, usize) {
    let mut n = 0usize;
    let mut f = 0usize;
    for m in MODULES {
        if supports(m.support, board).is_some() {
            n += 1;
            f += m.entries.len();
        }
    }
    (n, f)
}

/// Markdown 对照表（`micc --caps` 打印的那份）。
pub fn render_markdown() -> String {
    let mut s = String::new();
    s.push_str("# 板能力矩阵\n\n");
    s.push_str("> 生成物，勿手改。来源：`compiler/src/native_spec.rs` 每个模块的 `support`；\n");
    s.push_str("> 改完运行 `micc --emit-caps`，CI 用 `micc --check-caps` 校验不漂移。\n");
    s.push_str("> 按板看（每块板支持什么、缺什么）：[板能力.md](板能力.md)。\n\n");
    s.push_str("板子：");
    for (i, b) in BOARDS.iter().enumerate() {
        if i > 0 {
            s.push_str("、");
        }
        s.push_str(&format!("{}（`{}`）", b.name, b.id));
    }
    s.push_str("。\n\n");

    // ---- 1. 总览 ----
    s.push_str("## 1. 总览\n\n");
    s.push_str("| 模块 | 表名 | 函数数 |");
    for b in BOARDS {
        s.push_str(&format!(" {} |", b.id));
    }
    s.push('\n');
    s.push_str("|---|---|---:|");
    for _ in BOARDS {
        s.push_str("---|");
    }
    s.push('\n');
    for m in MODULES {
        s.push_str(&format!("| {} | `{}` | {} |", m.name, m.table, m.entries.len()));
        for b in BOARDS {
            let mark = if supports(m.support, b.id).is_some() { "✅" } else { "—" };
            s.push_str(&format!(" {} |", mark));
        }
        s.push('\n');
    }
    s.push_str(&format!("| **合计** | | **{}** |", total_functions()));
    for b in BOARDS {
        let n = MODULES
            .iter()
            .filter(|m| supports(m.support, b.id).is_some())
            .count();
        s.push_str(&format!(" **{}/{}** |", n, MODULES.len()));
    }
    s.push('\n');

    // ---- 2. 各模块边界 ----
    s.push_str("\n## 2. 各模块的硬边界\n\n");
    s.push_str("「未登记」表示该板没有这张表：`导入` 仍能过编译，调用会在运行期报「名字未定义」。\n");
    for m in MODULES {
        s.push_str(&format!(
            "\n### {} · `{}`（{} 个函数）\n\n| 板 | 硬边界 |\n|---|---|\n",
            m.name,
            m.table,
            m.entries.len()
        ));
        for b in BOARDS {
            match supports(m.support, b.id) {
                Some(limits) => s.push_str(&format!("| {} | {} |\n", b.name, limits)),
                None => s.push_str(&format!("| {} | 未登记 |\n", b.name)),
            }
        }
    }

    s.push_str("\n## 3. 语言侧怎么查（LI073）\n\n");
    s.push_str("同一份 `.jsh` 用两个内建问当前目标，不必按板写死分支：\n\n");
    s.push_str("```jsh\n如果 有模块(\"网络\"):\n    打印(网络获取(\"http://example.com/\", 64))\n否则:\n    打印(\"这块板没有网络\")\n```\n\n");
    s.push_str("- `有模块(模块名)`：这张表整张登记了才返回 `真`；名字写错或没登记都是 `假`。\n");
    s.push_str("- `有函数(函数名)`：单个原生函数是否可用（内建函数永远可用，不用查）。\n");
    s.push_str("- 不查就调用未登记的原生函数，运行期报 **E040**（不是 `E004 名字未定义`），消息里带函数名与模块名。\n");

    s.push_str("\n## 4. 新增能力时怎么改\n\n");
    s.push_str("1. 在 `compiler/src/native_spec.rs` 给模块加表项，并在 `support` 里写清「哪块板支持 + 硬边界」；\n");
    s.push_str("2. 跑 `micc --emit-native-header` 与 `micc --emit-caps`；\n");
    s.push_str("3. `micc --check-native`、`micc --check-caps` 都过之后再提交。\n");
    s
}

/// 按板一页（`docs/板能力.md`，LI077）：每块板支持什么、硬边界、缺什么。
pub fn render_boards_markdown() -> String {
    let mut s = String::new();
    s.push_str("# 板能力（按板）\n\n");
    s.push_str("> 生成物，勿手改。来源：`compiler/src/native_spec.rs` 每个模块的 `support`；\n");
    s.push_str("> 改完运行 `micc --emit-caps`，CI 用 `micc --check-caps` 校验不漂移。\n");
    s.push_str("> 三列对照见 [能力矩阵.md](能力矩阵.md)，机器读见 `spec/capabilities.json`。\n\n");

    s.push_str("## 总览\n\n| 板 | id | 支持模块 | 支持函数 | 定位 |\n|---|---|---:|---:|---|\n");
    for b in BOARDS {
        let (n, f) = board_counts(b.id);
        s.push_str(&format!(
            "| {} | `{}` | {}/{} | {} | {} |\n",
            b.name,
            b.id,
            n,
            MODULES.len(),
            f,
            b.note
        ));
    }

    for b in BOARDS {
        let (n, f) = board_counts(b.id);
        s.push_str(&format!(
            "\n## {} · `{}`\n\n{}\n\n支持 **{}/{}** 个模块、**{}** 个函数。\n\n",
            b.name,
            b.id,
            b.note,
            n,
            MODULES.len(),
            f
        ));
        s.push_str("| 模块 | 表名 | 函数 | 硬边界 |\n|---|---|---:|---|\n");
        for m in MODULES {
            if let Some(limits) = supports(m.support, b.id) {
                s.push_str(&format!(
                    "| {} | `{}` | {} | {} |\n",
                    m.name,
                    m.table,
                    m.entries.len(),
                    limits
                ));
            }
        }
        let missing: Vec<_> = MODULES
            .iter()
            .filter(|m| supports(m.support, b.id).is_none())
            .collect();
        if !missing.is_empty() {
            s.push_str(&format!(
                "\n### 这块板没有的模块（{}）\n\n| 模块 | 函数 | 说明 |\n|---|---:|---|\n",
                missing.len()
            ));
            for m in missing {
                s.push_str(&format!(
                    "| {} | {} | 未登记；`导入` 能过编译，调用在运行期报 E040 |\n",
                    m.name,
                    m.entries.len()
                ));
            }
        }
    }

    s.push_str("\n## 怎么用\n\n");
    s.push_str("- 编译期先问：`micc 程序.jsh --板 <id>`（LI076），这块板没有的模块报 **E154**；\n");
    s.push_str("- 运行期再问：`有模块(\"网络\")` / `有函数(\"网络获取\")`，没有就是 `假`，分支自己处理（LI073）；\n");
    s.push_str("- 板级别名：`板.板名()` / `板.板载灯()` / `板.时基单位()` / `板.能力(名字)`（LI074）；\n");
    s.push_str("- 时基统一：`时基.毫秒计数()` / `时基.微秒计数()` 三块板同一口径（LI075）。\n");
    s
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// `spec/capabilities.json`（给工具与后续能力探测用）。
pub fn render_json() -> String {
    let mut s = String::new();
    s.push_str("{\n  \"schema\": \"jishi.caps/1\",\n  \"boards\": [\n");
    for (i, b) in BOARDS.iter().enumerate() {
        s.push_str(&format!(
            "    {{ \"id\": \"{}\", \"name\": \"{}\", \"note\": \"{}\" }}{}\n",
            json_escape(b.id),
            json_escape(b.name),
            json_escape(b.note),
            if i + 1 < BOARDS.len() { "," } else { "" }
        ));
    }
    s.push_str("  ],\n  \"modules\": [\n");
    for (i, m) in MODULES.iter().enumerate() {
        s.push_str(&format!(
            "    {{\n      \"name\": \"{}\",\n      \"table\": \"{}\",\n      \"c_prefix\": \"{}\",\n      \"functions\": [",
            json_escape(m.name),
            json_escape(m.table),
            json_escape(m.c_prefix)
        ));
        for (j, e) in m.entries.iter().enumerate() {
            if j > 0 {
                s.push_str(", ");
            }
            s.push_str(&format!("\"{}\"", json_escape(e.name)));
        }
        s.push_str("],\n      \"support\": [\n");
        for (j, sp) in m.support.iter().enumerate() {
            s.push_str(&format!(
                "        {{ \"board\": \"{}\", \"limits\": \"{}\" }}{}\n",
                json_escape(sp.board),
                json_escape(sp.limits),
                if j + 1 < m.support.len() { "," } else { "" }
            ));
        }
        s.push_str(&format!(
            "      ]\n    }}{}\n",
            if i + 1 < MODULES.len() { "," } else { "" }
        ));
    }
    s.push_str("  ]\n}\n");
    s
}

fn read_or_fail(path: &PathBuf, what: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("读不了{} {}：{}", what, path.display(), e))
}

fn first_diff(want: &str, got: &str) -> String {
    for (i, (a, b)) in want.lines().zip(got.lines()).enumerate() {
        if a != b {
            return format!("第 {} 行不一致\n  期望：{}\n  实际：{}", i + 1, a, b);
        }
    }
    format!(
        "行数不一致：期望 {} 行，实际 {} 行",
        want.lines().count(),
        got.lines().count()
    )
}

/// `--emit-caps`：写三份入库产物。
pub fn write_files() -> Result<(), String> {
    let root = repo_root();
    let md_path = root.join(MD_PATH);
    let board_path = root.join(BOARD_MD_PATH);
    let json_path = root.join(JSON_PATH);
    if let Some(p) = json_path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("创建目录失败：{}", e))?;
    }
    std::fs::write(&md_path, render_markdown())
        .map_err(|e| format!("写不了 {}：{}", md_path.display(), e))?;
    std::fs::write(&board_path, render_boards_markdown())
        .map_err(|e| format!("写不了 {}：{}", board_path.display(), e))?;
    std::fs::write(&json_path, render_json())
        .map_err(|e| format!("写不了 {}：{}", json_path.display(), e))?;
    println!(
        "已生成 {}、{} 与 {}",
        md_path.display(),
        board_path.display(),
        json_path.display()
    );
    Ok(())
}

/// `--check-caps`：CI 防漂移（两份文件都要与 `native_spec.rs` 一致，结构本身也要自洽）。
pub fn check() -> Result<(), String> {
    // 结构自洽：板 id 唯一、模块至少一块板支持、support 里的板必须是已知板。
    let mut ids: Vec<&str> = Vec::new();
    for b in BOARDS {
        if ids.contains(&b.id) {
            return Err(format!("能力矩阵：板 id 重复 {}", b.id));
        }
        ids.push(b.id);
    }
    for m in MODULES {
        if m.support.is_empty() {
            return Err(format!("能力矩阵：模块 {} 没有标注任何板", m.name));
        }
        for sp in m.support {
            if !ids.contains(&sp.board) {
                return Err(format!(
                    "能力矩阵：模块 {} 标注了未知板 {}",
                    m.name, sp.board
                ));
            }
            if sp.limits.trim().is_empty() {
                return Err(format!("能力矩阵：模块 {} 的 {} 没写硬边界", m.name, sp.board));
            }
        }
        if m.entries.is_empty() {
            return Err(format!("能力矩阵：模块 {} 没有函数", m.name));
        }
    }

    let root = repo_root();
    let md_path = root.join(MD_PATH);
    let board_path = root.join(BOARD_MD_PATH);
    let json_path = root.join(JSON_PATH);
    let want_md = render_markdown();
    let want_board = render_boards_markdown();
    let want_json = render_json();

    let got_md = read_or_fail(&md_path, "能力矩阵 Markdown")?.replace("\r\n", "\n");
    if got_md != want_md {
        return Err(format!(
            "{} 与规范来源不一致：{}\n请运行 micc --emit-caps 重新生成",
            md_path.display(),
            first_diff(&want_md, &got_md)
        ));
    }
    let got_board = read_or_fail(&board_path, "板能力 Markdown")?.replace("\r\n", "\n");
    if got_board != want_board {
        return Err(format!(
            "{} 与规范来源不一致：{}\n请运行 micc --emit-caps 重新生成",
            board_path.display(),
            first_diff(&want_board, &got_board)
        ));
    }
    let got_json = read_or_fail(&json_path, "能力矩阵 JSON")?.replace("\r\n", "\n");
    if got_json != want_json {
        return Err(format!(
            "{} 与规范来源不一致：{}\n请运行 micc --emit-caps 重新生成",
            json_path.display(),
            first_diff(&want_json, &got_json)
        ));
    }
    println!(
        "能力矩阵通过校验：{} 个模块 / {} 块板 / {} 个函数（{}、{}）",
        MODULES.len(),
        BOARDS.len(),
        total_functions(),
        MD_PATH,
        BOARD_MD_PATH
    );
    Ok(())
}
