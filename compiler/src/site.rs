//! LI061：`micc site` —— 一份索引生成可直接托管的静态包站。
//!
//! 与 `tools/index-site.ps1`（LI028）同源，但把「站点生成」收进 `micc`：
//! - 只消费 `砾索引.toml`（本地文件或 URL）与 `micc publish` 已经写好的文档 HTML，
//!   **不复制包内容**（归档、文档都只做链接）；
//! - 产物是纯静态文件：`index.html` / `index.json` / `pkg/<包名>/index.html` / `.nojekyll`，
//!   样式与脚本全部内联，**没有任何外链依赖**，可以直接推 GitHub Pages；
//! - 静态搜索：包名/版本/来源都写进每行的 `data-search`，由内联脚本过滤，不需要服务端；
//! - 验签与撤销沿用 N8：给了 `--公钥` 就走 `ssh-keygen -Y verify`，签名缺失、被改、
//!   身份不匹配或公钥被 `@revoked` 都直接失败（E145），一个文件都不写。

use crate::error::{CompileError, Result};
use crate::pack_index::{self, IndexEntry, TempDirs, INDEX_NAME, VerifyKey};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

fn usage_err(msg: impl Into<String>) -> CompileError {
    CompileError::new("E125", 1, 1, msg)
}

fn usage() -> String {
    "micc site [--索引 <索引文件|URL>] [-o <输出目录>] [--公钥 <allowed_signers>] [--签名身份 <名字>]"
        .to_string()
}

pub fn cmd_site(args: &[String]) -> i32 {
    match do_site(args) {
        Ok(summary) => {
            println!("{}", summary);
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

fn do_site(args: &[String]) -> Result<String> {
    let mut index: Option<String> = None;
    let mut out = PathBuf::from("build/包站");
    let mut pubkey: Option<PathBuf> = None;
    let mut identity = String::from("li");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--索引" | "--index" => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--索引 后面要跟索引文件或 URL"));
                }
                index = Some(args[i].clone());
            }
            "-o" | "--出" | "--out" => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--出 后面要跟输出目录"));
                }
                out = PathBuf::from(&args[i]);
            }
            "--公钥" | "--pubkey" => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--公钥 后面要跟 allowed_signers 文件"));
                }
                pubkey = Some(PathBuf::from(&args[i]));
            }
            "--签名身份" | "--signer" => {
                i += 1;
                if i >= args.len() {
                    return Err(usage_err("--签名身份 后面要跟身份名"));
                }
                identity = args[i].clone();
            }
            "-h" | "--help" => return Err(usage_err(usage())),
            other => return Err(usage_err(format!("不认识的参数：{}（{}）", other, usage()))),
        }
        i += 1;
    }

    let source = index.unwrap_or_else(|| INDEX_NAME.to_string());
    let verify = pubkey.map(|p| VerifyKey {
        allowed_signers: p,
        identity: identity.clone(),
    });
    let mut temp = TempDirs::new();
    let idx = pack_index::load_index(&source, &mut temp, verify.as_ref())?;
    let signed = verify.is_some();

    let out_dir = if out.is_absolute() {
        out.clone()
    } else {
        std::env::current_dir()
            .map_err(|e| usage_err(format!("取当前目录失败：{}", e)))?
            .join(&out)
    };
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| usage_err(format!("建不了输出目录 {}：{}", out_dir.display(), e)))?;

    let mut all: Vec<&IndexEntry> = idx.by_name.values().flat_map(|v| v.iter()).collect();
    all.sort_by(|a, b| a.name.cmp(&b.name).then(b.version.cmp(&a.version)));
    let total = all.len();
    let now = now_local_text();
    let base_dir = idx.base_dir.as_deref();

    // 1. 每包一页：`pkg/<包名>/index.html`（只列元数据与链接，不搬包内容）。
    let mut groups: BTreeMap<String, Vec<&IndexEntry>> = BTreeMap::new();
    for e in &all {
        groups.entry(e.name.clone()).or_default().push(e);
    }
    let mut pages: BTreeMap<String, String> = BTreeMap::new();
    for (name, entries) in &groups {
        let dir = pkg_dir(name);
        let rel = format!("pkg/{}/index.html", dir);
        let page_dir = out_dir.join("pkg").join(&dir);
        let html = render_pkg_page(
            name,
            entries,
            &page_dir,
            base_dir,
            &source,
            &now,
            signed,
            &identity,
        );
        let path = out_dir.join(&rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| usage_err(format!("建不了目录 {}：{}", parent.display(), e)))?;
        }
        std::fs::write(&path, html.as_bytes())
            .map_err(|e| usage_err(format!("写不了 {}：{}", path.display(), e)))?;
        pages.insert(name.clone(), rel);
    }

    // 1b. 每板一页（LI077）：`板/<id>.html`，能力来自 native_spec 的 support，人看与 CI 都覆盖。
    let board_dir = out_dir.join("板");
    std::fs::create_dir_all(&board_dir)
        .map_err(|e| usage_err(format!("建不了目录 {}：{}", board_dir.display(), e)))?;
    for b in crate::native_spec::BOARDS {
        let path = board_dir.join(format!("{}.html", b.id));
        std::fs::write(&path, render_board_page(b).as_bytes())
            .map_err(|e| usage_err(format!("写不了 {}：{}", path.display(), e)))?;
    }

    // 2. 索引页 + 机读 JSON（字段与 `micc search --json` / index-site.ps1 对齐）。
    let index_html = render_index_page(
        &all,
        &pages,
        &out_dir,
        base_dir,
        &source,
        &now,
        signed,
        &identity,
        &board_nav(),
    );
    std::fs::write(out_dir.join("index.html"), index_html.as_bytes())
        .map_err(|e| usage_err(format!("写不了 index.html：{}", e)))?;
    std::fs::write(
        out_dir.join("index.json"),
        render_json(&all, &pages, &out_dir, base_dir, &source, &now, signed),
    )
    .map_err(|e| usage_err(format!("写不了 index.json：{}", e)))?;
    // GitHub Pages 专用：跳过 Jekyll，静态文件原样发布。
    std::fs::write(out_dir.join(".nojekyll"), b"")
        .map_err(|e| usage_err(format!("写不了 .nojekyll：{}", e)))?;

    let badge = if signed {
        format!("已验签（{}）", identity)
    } else {
        "未验签（只做哈希校验）".to_string()
    };
    Ok(format!(
        "包站已生成：{}\n  索引：{}\n  条目：{} 条（{} 个包）；验签：{}\n  JSON：{}",
        out_dir.join("index.html").display(),
        source,
        total,
        groups.len(),
        badge,
        out_dir.join("index.json").display()
    ))
}

/* ---------------- 渲染 ---------------- */

const STYLE: &str = r#"
  :root { color-scheme: light dark; --bg:#fbfaf7; --fg:#1d1b18; --muted:#6b6560; --line:#e4ded5; --accent:#8a4b19; --card:#fff; }
  @media (prefers-color-scheme: dark) { :root { --bg:#161513; --fg:#eae4da; --muted:#a0988e; --line:#34302b; --accent:#e0a26b; --card:#1e1c19; } }
  * { box-sizing: border-box; }
  body { margin:0; background:var(--bg); color:var(--fg); font:15px/1.6 "Segoe UI","Microsoft YaHei",system-ui,sans-serif; }
  main { max-width: 960px; margin: 0 auto; padding: 40px 20px 64px; }
  h1 { font-size: 26px; margin: 0 0 6px; letter-spacing: .04em; }
  h1 a { color: inherit; text-decoration: none; }
  .sub { color: var(--muted); margin: 0 0 20px; }
  .bar { display:flex; flex-wrap:wrap; gap:12px; align-items:center; margin: 18px 0 12px; }
  input[type=search] { flex:1 1 220px; padding:8px 10px; border:1px solid var(--line); border-radius:8px; background:var(--card); color:inherit; font:inherit; }
  .badge { padding:3px 10px; border:1px solid var(--line); border-radius:999px; color:var(--muted); font-size:13px; }
  table { width:100%; border-collapse: collapse; background:var(--card); border:1px solid var(--line); border-radius:10px; overflow:hidden; }
  th, td { text-align:left; padding:10px 12px; border-bottom:1px solid var(--line); vertical-align:top; }
  th { font-size:13px; color:var(--muted); font-weight:600; }
  tr:last-child td { border-bottom:0; }
  td:nth-child(1) { white-space:nowrap; font-weight:600; }
  td:nth-child(2) { white-space:nowrap; }
  td:nth-child(3) { word-break:break-all; }
  td.doc { white-space:nowrap; }
  td.boards { white-space:nowrap; }
  .muted { color: var(--muted); }
  .chip { padding:4px 12px; border:1px solid var(--line); border-radius:999px; background:var(--card); color:inherit; font:inherit; font-size:13px; cursor:pointer; }
  .chip.on { border-color: var(--accent); color: var(--accent); }
  code { font-family: ui-monospace,Consolas,monospace; font-size:12.5px; color:var(--muted); word-break:break-all; }
  a { color: var(--accent); }
  pre { background:var(--card); border:1px solid var(--line); border-radius:10px; padding:12px; overflow:auto; }
  footer { margin-top: 18px; color: var(--muted); font-size: 13px; word-break: break-all; }
"#;

#[allow(clippy::too_many_arguments)]
fn render_index_page(
    all: &[&IndexEntry],
    pages: &BTreeMap<String, String>,
    out_dir: &Path,
    base_dir: Option<&Path>,
    source: &str,
    now: &str,
    signed: bool,
    identity: &str,
    board_nav: &str,
) -> String {
    let mut rows = String::new();
    for e in all {
        let name = esc(&e.name);
        let page = pages
            .get(&e.name)
            .map(|p| esc(p))
            .unwrap_or_default();
        let link = esc(&rel_link(out_dir, base_dir, &e.source));
        let doc = match &e.doc {
            Some(d) => format!(
                "<a href=\"{}\">API 文档</a>",
                esc(&rel_link(out_dir, base_dir, d))
            ),
            None => "<span class=\"muted\">—</span>".to_string(),
        };
        let search = esc(&format!(
            "{} {} {}",
            e.name.to_lowercase(),
            e.version,
            e.source.to_lowercase()
        ));
        rows.push_str(&format!(
            "      <tr data-search=\"{}\" data-boards=\"{}\"><td><a href=\"{}\">{}</a></td><td>{}</td>\
<td><a href=\"{}\">{}</a></td><td><code>{}</code></td><td class=\"doc\">{}</td><td class=\"boards\">{}</td></tr>\n",
            search,
            boards_attr(e),
            page,
            name,
            e.version,
            link,
            esc(&e.source),
            esc(&e.hash),
            doc,
            boards_cell(e)
        ));
    }
    let count = all.len();
    let board_buttons = crate::native_spec::BOARDS
        .iter()
        .map(|b| {
            format!(
                "<button type=\"button\" class=\"chip\" data-board=\"{}\">{}</button>",
                esc(b.id),
                esc(b.name)
            )
        })
        .collect::<Vec<_>>()
        .join("\n    ");
    let badge = if signed {
        format!("已验签（{}）", esc(identity))
    } else {
        "未验签（只做哈希校验）".to_string()
    };
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="micc site">
<title>砾包站</title>
<style>{style}</style>
</head>
<body>
<main>
  <h1>砾包站</h1>
  <p class="sub">数据直接来自同一份 <code>砾索引.toml</code>：站点只读索引与文档，不维护第二套包目录，也不复制包内容。</p>
  <p class="sub">{board_nav}</p>
  <div class="bar">
    <input id="q" type="search" placeholder="按包名 / 版本 / 来源筛选…" autocomplete="off">
    <span class="badge" id="count">共 {count} 条</span>
    <span class="badge">{badge}</span>
  </div>
  <div class="bar" id="boards">
    <span class="muted">按板筛选：</span>
    <button type="button" class="chip on" data-board="">全部</button>
    {board_buttons}
  </div>
  <table>
    <thead><tr><th>包名</th><th>版本</th><th>来源</th><th>校验</th><th>文档</th><th>可运行板</th></tr></thead>
    <tbody id="rows">
{rows}    </tbody>
  </table>
  <footer>索引：{source}<br>生成时间：{now}　生成器：micc site</footer>
</main>
<script>
  const q = document.getElementById('q');
  const rows = Array.from(document.querySelectorAll('#rows tr'));
  const count = document.getElementById('count');
  const chips = Array.from(document.querySelectorAll('#boards button'));
  let cur = '';
  function apply() {{
    const v = q.value.trim().toLowerCase();
    let shown = 0;
    for (const row of rows) {{
      const textHit = !v || row.dataset.search.includes(v);
      // data-boards 为空 = 未声明（哪块板都不排除）；'-' = 声明了但一块都跑不了。
      const b = row.dataset.boards || '';
      const boardHit = !cur || b === '' || b.split(' ').includes(cur);
      const hit = textHit && boardHit;
      row.style.display = hit ? '' : 'none';
      if (hit) shown++;
    }}
    count.textContent = '共 ' + shown + ' 条';
  }}
  for (const chip of chips) {{
    chip.addEventListener('click', () => {{
      cur = chip.dataset.board;
      for (const c of chips) c.classList.toggle('on', c === chip);
      apply();
    }});
  }}
  q.addEventListener('input', apply);
</script>
</body>
</html>
"#,
        style = STYLE,
        count = count,
        badge = badge,
        rows = rows,
        board_buttons = board_buttons,
        board_nav = board_nav,
        source = esc(source),
        now = esc(now)
    )
}

/* ---------------- LI079：可运行板 ---------------- */

/// 条目能跑的板（id）；`None` = 条目没声明（旧索引），当作未知。
fn boards_of(e: &IndexEntry) -> Option<Vec<String>> {
    e.runnable_boards()
        .map(|v| v.into_iter().map(|s| s.to_string()).collect())
}

/// 表格里的「可运行板」单元格。
fn boards_cell(e: &IndexEntry) -> String {
    match boards_of(e) {
        None => "<span class=\"muted\">未声明</span>".to_string(),
        Some(list) if list.is_empty() => "<span class=\"muted\">无</span>".to_string(),
        Some(list) => esc(&list.join("、")),
    }
}

/// 索引页每行的 `data-boards`：空格分隔的板 id；未声明留空（按板筛选时不排除）。
fn boards_attr(e: &IndexEntry) -> String {
    match boards_of(e) {
        None => String::new(),
        Some(list) if list.is_empty() => "-".to_string(),
        Some(list) => list.join(" "),
    }
}

fn json_array(items: &[String]) -> String {
    let body = items
        .iter()
        .map(|s| format!("\"{}\"", json_str(s)))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{}]", body)
}

/// 索引页上的「按板看能力」导航（LI077）。
fn board_nav() -> String {
    let links = crate::native_spec::BOARDS
        .iter()
        .map(|b| {
            format!(
                "<a href=\"板/{}.html\">{}</a>",
                esc(b.id),
                esc(b.name)
            )
        })
        .collect::<Vec<_>>()
        .join("　");
    format!("按板看能力：{}", links)
}

/// 每板一页（LI077）：这块板支持的模块、硬边界，以及缺哪些。
fn render_board_page(b: &crate::native_spec::BoardSpec) -> String {
    let mut rows = String::new();
    let mut missing = String::new();
    let mut nmod = 0usize;
    let mut nfun = 0usize;
    let mut nmiss = 0usize;
    for m in crate::native_spec::MODULES {
        match m.support.iter().find(|s| s.board == b.id) {
            Some(sp) => {
                nmod += 1;
                nfun += m.entries.len();
                rows.push_str(&format!(
                    "<tr><td>{}</td><td><code>{}</code></td><td>{}</td><td>{}</td></tr>\n",
                    esc(m.name),
                    esc(m.table),
                    m.entries.len(),
                    esc(sp.limits)
                ));
            }
            None => {
                nmiss += 1;
                missing.push_str(&format!(
                    "<tr><td>{}</td><td>{}</td><td class=\"muted\">未登记；<code>导入</code> 能过编译，调用在运行期报 E040</td></tr>\n",
                    esc(m.name),
                    m.entries.len()
                ));
            }
        }
    }
    let missing_block = if nmiss == 0 {
        String::new()
    } else {
        format!(
            "<h2>这块板没有的模块（{nmiss}）</h2>\n<table>\n\
<thead><tr><th>模块</th><th>函数</th><th>说明</th></tr></thead>\n<tbody>\n{missing}</tbody>\n</table>\n"
        )
    };
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="micc site">
<title>板能力 · {name}</title>
<style>{style}</style>
</head>
<body>
<main>
  <h1>{name}</h1>
  <p class="sub">{note}<br>支持 <b>{nmod}/{total}</b> 个模块、<b>{nfun}</b> 个函数（<code>{id}</code>）。</p>
  <table>
    <thead><tr><th>模块</th><th>表名</th><th>函数</th><th>硬边界</th></tr></thead>
    <tbody>
{rows}    </tbody>
  </table>
{missing_block}  <footer><a href="../index.html">← 返回索引</a>　能力来源：compiler/src/native_spec.rs　生成器：micc site</footer>
</main>
</body>
</html>
"#,
        name = esc(b.name),
        note = esc(b.note),
        id = esc(b.id),
        nmod = nmod,
        total = crate::native_spec::MODULES.len(),
        nfun = nfun,
        rows = rows,
        missing_block = missing_block,
        style = STYLE
    )
}

#[allow(clippy::too_many_arguments)]
fn render_pkg_page(
    name: &str,
    entries: &[&IndexEntry],
    page_dir: &Path,
    base_dir: Option<&Path>,
    source: &str,
    now: &str,
    signed: bool,
    identity: &str,
) -> String {
    let mut rows = String::new();
    for e in entries {
        let link = esc(&rel_link(page_dir, base_dir, &e.source));
        let doc = match &e.doc {
            Some(d) => format!(
                "<a href=\"{}\">API 文档</a>",
                esc(&rel_link(page_dir, base_dir, d))
            ),
            None => "<span class=\"muted\">—</span>".to_string(),
        };
        rows.push_str(&format!(
            "      <tr><td>{}</td><td><a href=\"{}\">{}</a></td>\
<td><code>{}</code></td><td class=\"doc\">{}</td><td class=\"boards\">{}</td></tr>\n",
            e.version,
            link,
            esc(&e.source),
            esc(&e.hash),
            doc,
            boards_cell(e)
        ));
    }
    let latest = entries
        .iter()
        .map(|e| e.version.to_string())
        .next()
        .unwrap_or_default();
    let badge = if signed {
        format!("已验签（{}）", esc(identity))
    } else {
        "未验签（只做哈希校验）".to_string()
    };
    let install = format!("micc add {}@{}", name, latest);
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="micc site">
<title>{name} · 砾包站</title>
<style>{style}</style>
</head>
<body>
<main>
  <h1><code>{name}</code></h1>
  <p class="sub"><a href="../../index.html">← 返回索引</a>　共 {count} 个版本</p>
  <div class="bar"><span class="badge">{badge}</span></div>
  <table>
    <thead><tr><th>版本</th><th>来源</th><th>校验</th><th>文档</th><th>可运行板</th></tr></thead>
    <tbody>
{rows}    </tbody>
  </table>
  <h2>安装</h2>
  <pre>{install}</pre>
  <p class="muted">只链接归档与文档，站点里没有包内容；文档由 <code>micc publish</code> 与包源码同源生成。</p>
  <footer>索引：{source}<br>生成时间：{now}　生成器：micc site</footer>
</main>
</body>
</html>
"#,
        name = esc(name),
        style = STYLE,
        count = entries.len(),
        badge = badge,
        rows = rows,
        install = esc(&install),
        source = esc(source),
        now = esc(now)
    )
}

fn render_json(
    all: &[&IndexEntry],
    pages: &BTreeMap<String, String>,
    out_dir: &Path,
    base_dir: Option<&Path>,
    source: &str,
    now: &str,
    signed: bool,
) -> String {
    let mut s = String::from("{\"索引\":\"");
    s.push_str(&json_str(source));
    s.push_str("\",\"生成时间\":\"");
    s.push_str(&json_str(now));
    s.push_str("\",\"已验签\":");
    s.push_str(if signed { "true" } else { "false" });
    s.push_str(",\"条数\":");
    s.push_str(&all.len().to_string());
    s.push_str(",\"包\":[");
    for (i, e) in all.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!(
            "{{\"名字\":\"{}\",\"版本\":\"{}\",\"来源\":\"{}\",\"校验\":\"{}\",\"链接\":\"{}\",\"文档\":\"{}\",\"包页\":\"{}\",\"原生\":{},\"目标板\":{},\"可运行板\":{}}}",
            json_str(&e.name),
            e.version,
            json_str(&e.source),
            json_str(&e.hash),
            json_str(&rel_link(out_dir, base_dir, &e.source)),
            json_str(&match &e.doc {
                Some(d) => rel_link(out_dir, base_dir, d),
                None => String::new(),
            }),
            json_str(pages.get(&e.name).map(|s| s.as_str()).unwrap_or("")),
            json_array(&e.native_mods),
            json_array(&e.target_boards),
            match boards_of(e) {
                Some(list) => json_array(&list),
                None => "null".to_string(),
            }
        ));
    }
    s.push_str("]}");
    s
}

/* ---------------- 小工具 ---------------- */

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// 包名 → 目录名：只替换文件系统不接受的字符，中文原样保留。
fn pkg_dir(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if s.is_empty() || s == "." || s == ".." {
        s = "_".to_string();
    }
    s
}

fn is_http(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

/// 站点目录 → 索引里写的路径 的相对链接（正斜杠）；跨盘符退回绝对路径。
fn rel_link(out_dir: &Path, base_dir: Option<&Path>, target: &str) -> String {
    if is_http(target) {
        return target.to_string();
    }
    let raw = target.strip_prefix("file:").unwrap_or(target);
    let p = Path::new(raw);
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else if let Some(base) = base_dir {
        base.join(p)
    } else {
        return raw.replace('\\', "/");
    };
    let full = std::fs::canonicalize(&full).unwrap_or_else(|_| lexical(&full));
    let base = std::fs::canonicalize(out_dir).unwrap_or_else(|_| lexical(out_dir));
    relative(&base, &full)
}

/// 文件不存在时 `canonicalize` 会失败，这里只做词法归一（去掉 `.`、折叠 `..`）。
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn relative(base: &Path, target: &Path) -> String {
    let b: Vec<Component> = base.components().collect();
    let t: Vec<Component> = target.components().collect();
    let common = b.iter().zip(t.iter()).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return target.to_string_lossy().replace('\\', "/");
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..b.len() {
        parts.push("..".to_string());
    }
    for c in &t[common..] {
        parts.push(c.as_os_str().to_string_lossy().to_string());
    }
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

/// 本地时间文本（`YYYY-MM-DDTHH:MM:SS+08:00` 这种形状的简化版，取 UTC 偏移未知时写 `Z`）。
fn now_local_text() -> String {
    let secs = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(_) => 0,
    };
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant 的 `civil_from_days`（与 `runtime/include/jm_timefmt.h` 同算法）。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
