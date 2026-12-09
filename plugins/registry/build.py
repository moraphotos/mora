#!/usr/bin/env python3
"""Build the static Mora plugin index (plugins.moraphotos.com) from index.json.

    python3 plugins/registry/build.py   →   plugins/registry/dist/{index.json,index.html}
"""

import json
import shutil
from html import escape
from pathlib import Path

HERE = Path(__file__).resolve().parent
BRAND = HERE.parents[1] / "assets" / "brand"
DIST = HERE / "dist"
REQUIRED = ("id", "name", "license", "status", "summary", "source")


def load() -> dict:
    index = json.loads((HERE / "index.json").read_text(encoding="utf-8"))
    ids = [p["id"] for p in index["plugins"]]
    for p in index["plugins"]:
        missing = [k for k in REQUIRED if k not in p]
        if missing:
            raise SystemExit(f"{p.get('id', '?')}: missing {', '.join(missing)}")
    if len(ids) != len(set(ids)):
        raise SystemExit("duplicate plugin ids")
    return index


def row(p: dict) -> str:
    status = {"preview": ("Preview", "预览"), "planned": ("Planned", "计划中")}[p["status"]]
    meta = " · ".join(filter(None, [p["license"], p.get("version") and f"v{p['version']}"]))
    link = (
        f'<a href="{escape(p["source"])}"><span lang="en">Source →</span><span lang="zh">源码 →</span></a>'
        if p["source"]
        else '<span class="faint"><span lang="en">Not yet released</span><span lang="zh">尚未发布</span></span>'
    )
    return f"""
    <li>
      <div class="id mono">{escape(p["id"])}</div>
      <div class="body">
        <h2>{escape(p["name"])} <span class="status mono {p["status"]}"><span lang="en">{status[0]}</span><span lang="zh">{status[1]}</span></span></h2>
        <p><span lang="en">{escape(p["summary"]["en"])}</span><span lang="zh">{escape(p["summary"]["zh"])}</span></p>
      </div>
      <div class="side mono"><span>{escape(meta)}</span>{link}</div>
    </li>"""


PAGE = """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>Mora Photos · Plugins</title>
<meta name="description" content="Open-source plugins for Mora Photos, the self-hosted family photo library." />
<meta name="theme-color" content="#0a0a0b" />
<link rel="icon" type="image/svg+xml" href="mora-icon-dark.svg" />
<link rel="preconnect" href="https://fonts.googleapis.com" />
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin />
<link href="https://fonts.googleapis.com/css2?family=Instrument+Serif&family=Inter+Tight:wght@400;500&family=JetBrains+Mono&display=swap" rel="stylesheet" />
<style>
:root { --bg:#0a0a0b; --fg:#ecebe7; --mute:#8f8c85; --faint:#5d5b56; --line:rgba(236,230,218,.12); --silver:#cfc9bd; color-scheme:dark; }
* { box-sizing:border-box; }
body { margin:0; background:var(--bg); color:var(--fg); font:15px/1.6 "Inter Tight","PingFang SC",system-ui,sans-serif; -webkit-font-smoothing:antialiased; }
a { color:inherit; text-decoration:none; }
a:hover { color:var(--fg); }
button { font:inherit; color:var(--faint); background:none; border:0; padding:0; cursor:pointer; }
.mono { font-family:"JetBrains Mono",ui-monospace,Menlo,monospace; font-size:11px; letter-spacing:.06em; }
.wrap { max-width:1120px; margin:0 auto; padding-inline:24px; }
html[lang="en"] [lang="zh"], html[lang="zh-CN"] [lang="en"] { display:none; }
header { display:flex; align-items:center; justify-content:space-between; height:72px; }
.brand { display:flex; align-items:center; gap:10px; font-weight:500; font-size:14px; }
nav { display:flex; gap:28px; align-items:center; font-size:13px; color:var(--mute); }
nav button[aria-pressed="true"], nav button:hover { color:var(--fg); }
.lang { display:flex; gap:6px; color:var(--faint); }
.intro { padding:clamp(56px,12vh,130px) 0 56px; }
h1 { margin:0; font:400 clamp(40px,6vw,76px)/1.04 "Instrument Serif","Songti SC",serif; letter-spacing:-.01em; }
.intro p { max-width:34em; margin:24px 0 0; color:var(--mute); font-size:17px; }
ol { list-style:none; margin:0 0 120px; padding:0; border-top:1px solid var(--line); }
li { display:grid; grid-template-columns:minmax(0,1fr) minmax(0,1.6fr) 180px; gap:24px; align-items:baseline; padding:28px 0; border-bottom:1px solid var(--line); }
.id { color:var(--faint); overflow-wrap:anywhere; }
h2 { margin:0; font-size:18px; font-weight:500; }
.body p { margin:6px 0 0; color:var(--mute); }
.status { margin-left:8px; padding:2px 8px; border:1px solid var(--line); border-radius:999px; font-size:10px; text-transform:uppercase; color:var(--mute); vertical-align:2px; }
.status.planned { color:var(--faint); }
.side { display:flex; flex-direction:column; gap:6px; align-items:flex-end; color:var(--faint); }
.side a { color:var(--mute); }
.faint { color:var(--faint); }
.foot { display:flex; flex-wrap:wrap; gap:8px 28px; padding-top:28px; padding-bottom:44px; border-top:1px solid var(--line); color:var(--faint); }
@media (max-width:720px) {
  .wrap { padding-inline:16px; }
  li { grid-template-columns:minmax(0,1fr); gap:8px; }
  .side { flex-direction:row; justify-content:space-between; }
}
</style>
</head>
<body>
<header class="wrap">
  <a class="brand" href="https://moraphotos.com"><img src="mora-mark-transparent.svg" alt="" width="22" height="22" /><span>Mora Photos</span></a>
  <nav>
    <a href="https://github.com/moraphotos/mora">GitHub</a>
    <span class="lang"><button type="button" data-lang="en" aria-pressed="true">EN</button><span>/</span><button type="button" data-lang="zh" aria-pressed="false">中文</button></span>
  </nav>
</header>
<main class="wrap">
  <section class="intro">
    <h1><span lang="en">Plugins</span><span lang="zh">插件</span></h1>
    <p><span lang="en">Open-source plugins for Mora Photos. Each runs out of process and speaks the open plugin protocol. Everything here is under active development.</span><span lang="zh">Mora Photos 的开源插件。每个插件都在独立进程中运行，通过开放的插件协议接入。这里的一切都还在开发中。</span></p>
  </section>
  <ol>__ROWS__
  </ol>
</main>
<footer class="wrap"><div class="foot mono">
  <span>Mora Photos</span><span>AGPL-3.0</span>
  <a href="https://github.com/moraphotos/mora">moraphotos/mora on GitHub</a>
  <a href="index.json">index.json</a>
  <a href="mailto:lucas@moraphotos.com">lucas@moraphotos.com</a>
</div></footer>
<script>
(function () {
  var buttons = document.querySelectorAll("[data-lang]");
  function set(lang) {
    document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    buttons.forEach(function (b) { b.setAttribute("aria-pressed", String(b.dataset.lang === lang)); });
    try { localStorage.setItem("mora.lang", lang); } catch (e) {}
  }
  buttons.forEach(function (b) { b.addEventListener("click", function () { set(b.dataset.lang); }); });
  var saved = null;
  try { saved = localStorage.getItem("mora.lang"); } catch (e) {}
  set(saved || (navigator.language.toLowerCase().indexOf("zh") === 0 ? "zh" : "en"));
})();
</script>
</body>
</html>
"""


def main() -> None:
    index = load()
    if DIST.exists():
        shutil.rmtree(DIST)
    DIST.mkdir()
    (DIST / "index.json").write_text(json.dumps(index, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    html = PAGE.replace("__ROWS__", "".join(row(p) for p in index["plugins"]))
    (DIST / "index.html").write_text(html, encoding="utf-8")
    for name in ("mora-mark-transparent.svg", "mora-icon-dark.svg"):
        shutil.copy(BRAND / name, DIST / name)
    print(f"built {len(index['plugins'])} plugins → {DIST}")


if __name__ == "__main__":
    main()
