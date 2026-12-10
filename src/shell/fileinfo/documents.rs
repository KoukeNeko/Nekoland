//! What documents hold: PDFs, office documents, fonts, archives and e-books.

use super::*;

pub(super) fn pdf_block(path: &Path) -> Option<Block> {
    let output = run("pdfinfo", &["-isodates".as_ref(), path.as_os_str()])?;
    let info = |key: &str| -> Option<String> {
        output.lines().find_map(|line| {
            let value = line.strip_prefix(key)?.strip_prefix(':')?.trim();
            (!value.is_empty()).then(|| value.to_string())
        })
    };
    let page_size = info("Page size").map(|size| {
        // `595.276 x 841.89 pts (A4)`: the paper's name when it has one, else millimetres.
        match (size.find('('), size.rfind(')')) {
            (Some(open), Some(close)) if open < close => size[open + 1..close].to_string(),
            _ => {
                let numbers: Vec<f64> = size
                    .split_whitespace()
                    .filter_map(|part| part.parse().ok())
                    .collect();
                match numbers[..] {
                    [width, height, ..] => {
                        format!("{:.0} × {:.0} mm", width / 72.0 * 25.4, height / 72.0 * 25.4)
                    }
                    _ => size,
                }
            }
        }
    });
    let mut more = Vec::new();
    push_wide(&mut more, "主旨", info("Subject"));
    push_wide(&mut more, "關鍵字", info("Keywords"));
    push(&mut more, "建立者", info("Creator"));
    push(&mut more, "製作者", info("Producer"));
    push(
        &mut more,
        "文件建立",
        info("CreationDate").map(|date| date_text(&date)),
    );
    push(
        &mut more,
        "文件修改",
        info("ModDate").map(|date| date_text(&date)),
    );
    block(
        "PDF",
        RED,
        vec![
            title(info("Title"), 15.0, None, info("Author")),
            specs(specs_first_colored(vec![
                spec(
                    info("Pages").map(|pages| number(pages.parse::<u64>().unwrap_or_default())),
                    "頁數",
                    false,
                ),
                spec(page_size, "頁面大小", false),
                spec(info("PDF version"), "PDF 版本", false),
                spec(
                    info("Encrypted").map(|yes| yes_no(yes.starts_with("yes"))),
                    "已加密",
                    false,
                ),
            ])),
            fields(more, 2),
        ],
    )
}

pub(super) fn office_block(path: &Path) -> Option<Block> {
    let tags = exiftool(path)?;
    let mut more = Vec::new();
    push_wide(&mut more, "主旨", tag(&tags, &["Subject"]));
    push_wide(&mut more, "關鍵字", tag(&tags, &["Keywords"]));
    push_wide(&mut more, "註解", tag(&tags, &["Description", "Comments"]));
    push(
        &mut more,
        "文件建立",
        tag(&tags, &["CreateDate", "CreationDate"]).map(|date| date_text(&date)),
    );
    push(
        &mut more,
        "文件修改",
        tag(&tags, &["ModifyDate", "Date"]).map(|date| date_text(&date)),
    );
    push(
        &mut more,
        "修改者",
        tag(&tags, &["LastModifiedBy", "InitialCreator"]),
    );
    push(&mut more, "公司", tag(&tags, &["Company"]));
    push(&mut more, "類別", tag(&tags, &["Category"]));
    block(
        "Office 文件",
        BLUE,
        vec![
            title(
                tag(&tags, &["Title"]),
                15.0,
                None,
                tag(&tags, &["Creator", "Author"]),
            ),
            specs(specs_first_colored(vec![
                spec(
                    tag(&tags, &["Pages", "Document-statisticPage-count"]),
                    "頁數",
                    false,
                ),
                spec(
                    tag(&tags, &["Words", "Document-statisticWord-count"]),
                    "字數",
                    false,
                ),
                spec(tag(&tags, &["Document-statisticTable-count"]), "工作表數", false),
                spec(tag(&tags, &["Slides"]), "投影片數", false),
            ])),
            fields(more, 2),
        ],
    )
}

pub(super) fn font_block(path: &Path) -> Option<Block> {
    let tags = exiftool(path).unwrap_or_default();
    let mut more = Vec::new();
    push(&mut more, "名稱", tag(&tags, &["FontName"]));
    push(
        &mut more,
        "版本",
        tag(&tags, &["NameTableVersion", "FontVersion"]),
    );
    push(&mut more, "字形數", glyph_count(path).map(number));
    push(&mut more, "設計者", tag(&tags, &["Designer"]));
    push_wide(&mut more, "版權", tag(&tags, &["Copyright"]));
    block(
        "字型",
        GREEN,
        vec![
            title(
                tag(&tags, &["FontFamily"]),
                15.0,
                tag(&tags, &["FontSubfamily"]),
                None,
            ),
            font_sample(path).map(Part::Sample),
            fields(more, 2),
        ],
    )
}

/// The font's sample, drawn by HarfBuzz's hb-view: Pango cannot set text in a font that is
/// not installed without adding it to every font Nekoland draws with.
pub(super) fn font_sample(path: &Path) -> Option<Vec<u8>> {
    let size = FONT_SAMPLE_POINTS * crate::text::picture_scale();
    let output = Command::new("timeout")
        .arg(TOOL_SECONDS)
        .arg("hb-view")
        .arg(format!("--font-size={size}"))
        .args(["--margin=0", "--background=#00000000", "--foreground=#000000"])
        .arg("--output-format=png")
        .arg(path)
        .arg(FONT_SAMPLE)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (output.status.success() && !output.stdout.is_empty()).then_some(output.stdout)
}

/// How many glyphs a TrueType or OpenType font has, from its `maxp` table.
pub(super) fn glyph_count(path: &Path) -> Option<u64> {
    let start = first_bytes(path, 64 << 10);
    let u16_at = |at: usize| Some(u16::from_be_bytes(start.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_be_bytes(start.get(at..at + 4)?.try_into().ok()?));
    let tables = u16_at(4)? as usize;
    (0..tables).find_map(|table| {
        let record = 12 + table * 16;
        (start.get(record..record + 4)? == b"maxp")
            .then(|| u16_at(u32_at(record + 8)? as usize + 4))
            .flatten()
            .map(u64::from)
    })
}

/// What an archive holds, read without taking it apart.
pub(super) fn archive_block(path: &Path, meta: &std::fs::Metadata, ext: &str) -> Option<Block> {
    let output = Command::new("timeout")
        .arg(TOOL_SECONDS)
        .args(["bsdtar", "-tvf"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let errors = String::from_utf8_lossy(&output.stderr).to_lowercase();
    let start = first_bytes(path, 8);
    // A zip's first file says in its flags whether it is encrypted.
    let zip_encrypted = start.starts_with(b"PK\x03\x04") && start.get(6).is_some_and(|flags| flags & 1 == 1);
    let encrypted = zip_encrypted || errors.contains("encrypt") || errors.contains("passphrase");
    let listing = String::from_utf8_lossy(&output.stdout);
    let files: Vec<u64> = listing
        .lines()
        .filter(|line| !line.starts_with('d'))
        .filter_map(|line| line.split_whitespace().nth(4)?.parse().ok())
        .collect();
    if files.is_empty() && !encrypted {
        return None;
    }
    let uncompressed: u64 = files.iter().sum();
    let format = match ext {
        "gz" | "tgz" => "tar.gz".to_string(),
        "bz2" | "tbz2" => "tar.bz2".to_string(),
        "xz" | "txz" => "tar.xz".to_string(),
        "zst" => "tar.zst".to_string(),
        other => other.to_uppercase(),
    };
    let mut more = Vec::new();
    push(&mut more, "格式", Some(format));
    if uncompressed > 0 {
        let saved = 1.0 - meta.len() as f64 / uncompressed as f64;
        push(
            &mut more,
            "壓縮率",
            Some(format!("{:.0}%", saved.max(0.0) * 100.0)),
        );
    }
    block(
        "壓縮檔",
        BROWN,
        vec![
            hero(
                (!files.is_empty()).then(|| number(files.len() as u64)),
                (!files.is_empty()).then(|| "個檔案".to_string()),
                encrypted.then(|| "已加密".to_string()),
            ),
            (uncompressed > 0).then(|| {
                Part::Sizes(vec![
                    ("未壓縮".into(), uncompressed, Shade::Fill),
                    ("壓縮檔".into(), meta.len(), Shade::Accent),
                ])
            }),
            fields(more, 3),
        ],
    )
}

/// An e-book's title, author and publisher, from the package document inside it.
pub(super) fn ebook_block(path: &Path) -> Option<Block> {
    let member = |name: &str| run("bsdtar", &["-xOf".as_ref(), path.as_os_str(), name.as_ref()]);
    let container = member("META-INF/container.xml")?;
    let at = container.find("full-path=\"")? + "full-path=\"".len();
    let package = member(&container[at..at + container[at..].find('"')?])?;
    let element = |name: &str| -> Option<String> {
        let open = package.find(&format!("<dc:{name}"))?;
        let start = open + package[open..].find('>')? + 1;
        let end = start + package[start..].find(&format!("</dc:{name}>"))?;
        Some(strip_tags(&package[start..end]))
    };
    let isbn = package
        .match_indices("<dc:identifier")
        .filter_map(|(open, _)| {
            let start = open + package[open..].find('>')? + 1;
            let value = &package[start..start + package[start..].find('<')?];
            let digits: String = value.chars().filter(char::is_ascii_alphanumeric).collect();
            (digits.len() == 13 || digits.len() == 10)
                .then(|| value.trim().trim_start_matches("urn:isbn:").to_string())
        })
        .next();
    let mut more = Vec::new();
    push_wide(&mut more, "書名", element("title"));
    push(&mut more, "作者", element("creator"));
    push(&mut more, "出版社", element("publisher"));
    push(
        &mut more,
        "出版日期",
        element("date").map(|date| date_text(&date)),
    );
    push(&mut more, "ISBN", isbn);
    push(&mut more, "語言", element("language"));
    push_wide(&mut more, "內容簡介", element("description"));
    block("電子書", BROWN, vec![fields(more, 2)])
}

pub(super) fn strip_tags(text: &str) -> String {
    let mut plain = String::new();
    let mut inside = false;
    for character in text.chars() {
        match character {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => plain.push(character),
            _ => {}
        }
    }
    plain
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
