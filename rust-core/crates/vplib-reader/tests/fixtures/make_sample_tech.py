#!/usr/bin/env python3
"""Generate tests/fixtures/sample_tech.epub for the vplib-reader golden test.

The archive contains:
  * a valid 24x12 RGB PNG (real decodable file, not a fake header),
  * three chapters covering tab-indented code, an unbreakable long code line,
    inline code, ul/ol lists, tables, dl/df/dd, sup/sub and an image,
  * four stylesheets chained through @import (tokens -> base -> chapter/lists).
"""
import struct
import zipfile
import zlib
from pathlib import Path

OUT = Path(__file__).resolve().parent / "sample_tech.epub"


def png(width, height, rgb=(198, 84, 42)):
    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    raw = b"".join(b"\x00" + bytes(rgb) * width for _ in range(height))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


CONTAINER = """<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"""

OPF = """<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">urn:conilibrary:golden:sample-tech</dc:identifier>
    <dc:title>Golden Tech Sample</dc:title>
    <dc:creator>ConiLibrary Tests</dc:creator>
    <dc:language>zh-CN</dc:language>
  </metadata>
  <manifest>
    <item id="tokens" href="css/tokens.css" media-type="text/css"/>
    <item id="base" href="css/base.css" media-type="text/css"/>
    <item id="chapter" href="css/chapter.css" media-type="text/css"/>
    <item id="lists" href="css/lists.css" media-type="text/css"/>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch01" href="Text/ch01.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch02" href="Text/ch02.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch03" href="Text/ch03.xhtml" media-type="application/xhtml+xml"/>
    <item id="diagram" href="images/diagram.png" media-type="image/png"/>
  </manifest>
  <spine>
    <itemref idref="ch01"/>
    <itemref idref="ch02"/>
    <itemref idref="ch03"/>
  </spine>
</package>
"""

TOKENS = """/* Design tokens folded in through @import. */
pre, code {
  font-family: "jetbrains mono", "consolas", monospace;
}

pre {
  background-color: #f5f5f5;
}

sup, sub {
  font-size: 70%;
}
"""

BASE = """@import "tokens.css";

body {
  line-height: 1.75;
}

h1 {
  color: #123c69;
}

h2 {
  color: #1b5e20;
}

table {
  border-collapse: collapse;
  width: 100%;
}

th, td {
  border: 1px solid #7a7a7a;
  padding: 4px 8px;
}

th {
  background-color: #e8eef5;
}

ul, ol {
  padding-left: 1.5em;
}

li {
  margin: 0.2em 0;
}
"""

CHAPTER = """@import "base.css";

p {
  margin: 0.6em 0;
}

.lead {
  font-size: 110%;
}
"""

LISTS = """@import "base.css";

dl {
  margin: 1em 0;
}

dt {
  font-weight: bold;
}

dd {
  margin-left: 2em;
}
"""

CH01 = """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
  <title>第一章 布局基础</title>
  <link rel="stylesheet" href="../css/chapter.css"/>
  <link rel="stylesheet" href="../css/lists.css"/>
</head>
<body>
  <h1>第一章 布局基础</h1>
  <p class="lead">本章通过 <code>Vec&lt;T&gt;</code> 说明字符偏移与分页的关系。</p>
  <pre><code class="language-rust">fn main() {
	let samples = vec!["golden", "tech"];
	for sample in samples {
		// 标签缩进必须保留
		println!("{}", sample);
	}
}</code></pre>
  <pre><code class="language-rust">// golden comment for syntax color coverage
const TOKEN = "ConiLibraryGoldenTechSample0123456789ConiLibraryGoldenTechSample0123456789ConiLibraryGoldenTechSample0123456789ConiLibraryGoldenTechSample0123456789ConiLibraryGoldenTechSample0123456789ConiLibraryGoldenTechSample0123456789";</code></pre>
  <p>这段没有空格的超长代码令牌不能自然换行：ConiLibraryGoldenTechSample012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789</p>
  <h2>列表与表格</h2>
  <ul>
    <li>无序列表第一项：强调 <em>排版</em> 与 <code>char_offset</code>。</li>
    <li>无序列表第二项。</li>
  </ul>
  <ol>
    <li>有序列表第一项。</li>
    <li>有序列表第二项：包含 <code>E = mc<sup>2</sup></code> 与 <code>H<sub>2</sub>O</code>。</li>
  </ol>
  <table>
    <thead><tr><th>参数</th><th>数值</th></tr></thead>
    <tbody>
      <tr><td>page-width</td><td>1360</td></tr>
      <tr><td>page-height</td><td>910</td></tr>
    </tbody>
  </table>
  <h2>术语表</h2>
  <dl>
    <dt>字符偏移（char_offset）</dt>
    <dd>从章节起始位置开始的字符索引，用于锚定阅读位置与高亮。</dd>
    <dt>双页布局（spread）</dt>
    <dd>宽视口下左右两页对开，中缝为书脊。</dd>
  </dl>
  <figure>
    <img src="../images/diagram.png" width="100" height="100" alt="布局示意图"/>
    <figcaption>图 1 双页分页示意</figcaption>
  </figure>
</body>
</html>
"""

CH02 = """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
  <title>第二章 图像与表格</title>
  <link rel="stylesheet" href="../css/lists.css"/>
  <link rel="stylesheet" href="../css/chapter.css"/>
</head>
<body>
  <h1>第二章 图像与表格</h1>
  <p>插图使用真实 PNG 资源，布局阶段会读取 PNG 头部获取自然尺寸并保持宽高比。</p>
  <figure>
    <img src="../images/diagram.png" alt="双页示意"/>
    <figcaption>图 2 图像自然尺寸</figcaption>
  </figure>
  <ul>
    <li>图片之后的列表项。</li>
  </ul>
  <table>
    <thead><tr><th>键</th><th>值</th></tr></thead>
    <tbody>
      <tr><td>spread</td><td>dual</td></tr>
      <tr><td>anchor</td><td>char_offset</td></tr>
    </tbody>
  </table>
  <pre><code class="language-go">package main

import "fmt"

func main() {
	fmt.Println("golden epub")
}</code></pre>
</body>
</html>
"""

CH03 = """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
  <title>第三章 收尾</title>
  <link rel="stylesheet" href="../css/chapter.css"/>
</head>
<body>
  <h1>第三章 收尾</h1>
  <p>最后一段用于验证跨章节的全局字符偏移连续性：段落与上一章的最后一个块之间只相差一个分隔符。</p>
  <dl>
    <dt>终点</dt>
    <dd>完整样本。</dd>
  </dl>
</body>
</html>
"""

NAV = """<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>目录</title></head>
<body>
  <nav epub:type="toc" id="toc">
    <h1>目录</h1>
    <ol>
      <li><a href="Text/ch01.xhtml">第一章 布局基础</a></li>
      <li><a href="Text/ch02.xhtml">第二章 图像与表格</a></li>
      <li><a href="Text/ch03.xhtml">第三章 收尾</a></li>
    </ol>
  </nav>
</body>
</html>
"""


def main():
    with zipfile.ZipFile(OUT, "w") as zf:
        zf.writestr("mimetype", "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        zf.writestr("META-INF/container.xml", CONTAINER)
        zf.writestr("OEBPS/content.opf", OPF)
        zf.writestr("OEBPS/css/tokens.css", TOKENS)
        zf.writestr("OEBPS/css/base.css", BASE)
        zf.writestr("OEBPS/css/chapter.css", CHAPTER)
        zf.writestr("OEBPS/css/lists.css", LISTS)
        zf.writestr("OEBPS/nav.xhtml", NAV)
        zf.writestr("OEBPS/Text/ch01.xhtml", CH01)
        zf.writestr("OEBPS/Text/ch02.xhtml", CH02)
        zf.writestr("OEBPS/Text/ch03.xhtml", CH03)
        zf.writestr("OEBPS/images/diagram.png", png(24, 12))
    print(f"wrote {OUT} ({OUT.stat().st_size} bytes)")


if __name__ == "__main__":
    main()