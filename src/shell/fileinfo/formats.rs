//! Kinds read from their own bytes or with their own tool: disk images, desktop entries,
//! packages, programs, databases, Xcode projects, 3D models, vector and layered pictures.

use super::*;

/// A CD or DVD image's volume, a virtual machine's disk, or a raw disk's partitions.
pub(super) fn disk_block(path: &Path, meta: &std::fs::Metadata, ext: &str) -> Option<Block> {
    let mut specs = Vec::new();
    let mut sizes = Vec::new();
    let mut more = Vec::new();
    let start = first_bytes(path, 34 << 10);
    if start.get(32769..32774) == Some(b"CD001") {
        specs.push(spec(Some("ISO 9660".into()), "格式", false));
        let volume = String::from_utf8_lossy(&start[32808..32840]).trim().to_string();
        let blocks = u32::from_le_bytes(start[32848..32852].try_into().ok()?);
        sizes.push(("總大小".into(), u64::from(blocks) * 2048, Shade::Fill));
        push(&mut more, "磁碟區名稱", Some(volume));
        push(
            &mut more,
            "可開機",
            Some(yes_no(
                start.get(34823..34828) == Some(b"CD001") && start.get(34816) == Some(&0),
            )),
        );
    } else if start.starts_with(b"QFI\xfb") {
        specs.push(spec(Some("qcow2".into()), "格式", false));
        let virtual_size = u64::from_be_bytes(start.get(24..32)?.try_into().ok()?);
        sizes.push(("總大小".into(), virtual_size, Shade::Fill));
        sizes.push(("壓縮大小".into(), meta.blocks() * 512, Shade::Track));
        // Byte 32 on starts the encryption method, 0 for none.
        let encryption = u32::from_be_bytes(start.get(32..36)?.try_into().ok()?);
        push(&mut more, "加密狀態", Some(yes_no(encryption != 0)));
    } else if ext == "img" {
        specs.push(spec(Some("Raw".into()), "格式", false));
        let scheme = if start.get(512..520) == Some(b"EFI PART") {
            Some("GPT")
        } else if start.get(510..512) == Some(&[0x55, 0xaa]) {
            Some("MBR")
        } else {
            None
        };
        specs.push(spec(scheme.map(String::from), "分割區配置", false));
        sizes.push(("總大小".into(), meta.len(), Shade::Fill));
    } else {
        return None;
    }
    block(
        "磁碟映像",
        CYAN,
        vec![
            self::specs(specs.into_iter().flatten().collect()),
            (!sizes.is_empty()).then_some(Part::Sizes(sizes)),
            fields(more, 3),
        ],
    )
}

/// An application's desktop entry: its name, what it runs and what kind it is.
pub(super) fn desktop_entry_block(path: &Path) -> Option<Block> {
    let text = std::fs::read_to_string(path).ok()?;
    let entry = text.split("[Desktop Entry]").nth(1)?.split("\n[").next()?;
    let language = std::env::var("LANG").unwrap_or_default();
    let language = language.split('.').next().unwrap_or_default();
    let key = |name: &str| -> Option<String> {
        let plain = format!("{name}=");
        let local = format!("{name}[{language}]=");
        let line = |prefix: &str| {
            entry
                .lines()
                .find_map(|line| line.strip_prefix(prefix).map(str::to_string))
        };
        line(&local).or_else(|| line(&plain))
    };
    let mut more = Vec::new();
    push_wide(
        &mut more,
        "識別碼",
        path.file_stem().map(|stem| stem.to_string_lossy().into_owned()),
    );
    push_wide(&mut more, "指令", key("Exec"));
    push(
        &mut more,
        "類別",
        key("Categories").map(|categories| categories.trim_end_matches(';').replace(';', ", ")),
    );
    push(
        &mut more,
        "版本",
        key("X-AppImage-Version").or_else(|| key("Version")),
    );
    block(
        "應用程式",
        BLUE,
        vec![title(key("Name"), 15.0, None, key("Comment")), fields(more, 2)],
    )
}

/// A Debian package's name, version and what it is for.
pub(super) fn deb_block(path: &Path) -> Option<Block> {
    let output = run("dpkg-deb", &["-f".as_ref(), path.as_os_str()])?;
    let field = |name: &str| -> Option<String> {
        output.lines().find_map(|line| {
            line.strip_prefix(name)?
                .strip_prefix(':')
                .map(|value| value.trim().to_string())
        })
    };
    let mut more = Vec::new();
    push_wide(&mut more, "套件", field("Package"));
    push(&mut more, "架構", field("Architecture"));
    push(
        &mut more,
        "安裝大小",
        field("Installed-Size")
            .and_then(|kilobytes| kilobytes.parse::<u64>().ok())
            .map(|kilobytes| size_text(kilobytes * 1024)),
    );
    push_wide(&mut more, "維護者", field("Maintainer"));
    push_wide(&mut more, "描述", field("Description"));
    block(
        "Debian 套件",
        BLUE,
        vec![hero(field("Version"), None, field("Section")), fields(more, 2)],
    )
}

/// An executable's architecture, type and how it is linked, as `file` tells.
pub(super) fn executable_block(path: &Path) -> Option<Block> {
    let output = run("file", &["-b".as_ref(), path.as_os_str()])?;
    let parts: Vec<&str> = output.trim().split(", ").collect();
    let class = parts.first()?.strip_prefix("ELF ")?;
    let architecture = parts.get(1).map(std::string::ToString::to_string);
    let linking = parts
        .iter()
        .find(|part| part.ends_with("linked"))
        .map(|part| match *part {
            "dynamically linked" => "動態".to_string(),
            "statically linked" => "靜態".to_string(),
            other => other.to_string(),
        });
    let kernel = parts
        .iter()
        .find_map(|part| part.strip_prefix("for GNU/Linux "))
        .map(|version| format!("Linux {version}"));
    let mut more = Vec::new();
    push(&mut more, "架構", architecture);
    push(&mut more, "檔案類型", Some(class.to_string()));
    push(&mut more, "連結", linking);
    push(&mut more, "最低核心", kernel);
    push(
        &mut more,
        "符號",
        parts.iter().find(|part| part.ends_with("stripped")).map(|part| {
            if part.starts_with("not") {
                "保留"
            } else {
                "已移除"
            }
            .to_string()
        }),
    );
    push_wide(
        &mut more,
        "載入器",
        parts
            .iter()
            .find_map(|part| part.strip_prefix("interpreter "))
            .map(String::from),
    );
    push_wide(
        &mut more,
        "BuildID",
        parts
            .iter()
            .find_map(|part| part.split_once("]=").map(|(_, id)| id.to_string())),
    );
    block("執行檔", BLUE, vec![fields(more, 2)])
}

/// A SQLite database's tables and rows, read without writing to it.
pub(super) fn sqlite_block(path: &Path) -> Option<Block> {
    let start = first_bytes(path, 100);
    if !start.starts_with(b"SQLite format 3\0") || start.len() < 100 {
        return None;
    }
    let u32_at = |at: usize| u32::from_be_bytes(start[at..at + 4].try_into().expect("4 bytes"));
    let page_size = match u16::from_be_bytes([start[16], start[17]]) {
        1 => 65536,
        size => u32::from(size),
    };
    let encoding = match u32_at(56) {
        2 => "UTF-16le",
        3 => "UTF-16be",
        _ => "UTF-8",
    };
    let sqlite = |query: &str| {
        run(
            "sqlite3",
            &[
                "-readonly".as_ref(),
                "-safe".as_ref(),
                "-batch".as_ref(),
                path.as_os_str(),
                query.as_ref(),
            ],
        )
    };
    let mut counts = std::collections::HashMap::new();
    let mut tables = Vec::new();
    if let Some(listing) = sqlite("SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'") {
        for line in listing.lines() {
            if let Some((kind, name)) = line.split_once('|') {
                *counts.entry(kind.to_string()).or_insert(0u64) += 1;
                if kind == "table" {
                    tables.push(name.to_string());
                }
            }
        }
    }
    let rows = (!tables.is_empty() && tables.len() <= 200)
        .then(|| {
            let sum = tables
                .iter()
                .map(|table| format!("(SELECT count(*) FROM \"{}\")", table.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join("+");
            sqlite(&format!("SELECT {sum}"))?.trim().parse::<u64>().ok()
        })
        .flatten();
    let count = |kind: &str| counts.get(kind).copied();
    let mut more = Vec::new();
    push(&mut more, "資料表數", count("table").map(number));
    push(&mut more, "索引數", count("index").map(number));
    push(&mut more, "觸發器數", count("trigger").map(number));
    push(&mut more, "視圖數", count("view").map(number));
    push(&mut more, "總列數", rows.map(number));
    push(&mut more, "架構版本", Some(u32_at(40).to_string()));
    push(&mut more, "頁面大小", Some(format!("{page_size} bytes")));
    push(&mut more, "編碼", Some(encoding.to_string()));
    block("SQLite", BLUE, vec![fields(more, 2)])
}

/// An Xcode project's targets, Swift version and deployment target, read from its
/// `project.pbxproj`, or a workspace's projects, as FinderHover reads them.
pub(super) fn xcode_block(path: &Path) -> Option<Block> {
    let (file, workspace) = match extension(path).as_str() {
        "xcodeproj" => ("project.pbxproj", false),
        "xcworkspace" => ("contents.xcworkspacedata", true),
        _ => return None,
    };
    let file = path.join(file);
    let (text, _) = text_of(&file, &std::fs::metadata(&file).ok()?)?;
    let count = |marker: &str| text.matches(marker).count();
    let mut more = Vec::new();
    if workspace {
        push(&mut more, "Target 數", Some(number(count("<FileRef") as u64)));
        return block("Xcode 專案", BLUE, vec![fields(more, 2)]);
    }
    // `KEY = value;`, the first one, unquoted.
    let setting = |key: &str| {
        let rest = text.split(&format!("{key} = ")).nth(1)?;
        let value = rest.split(';').next()?.trim().trim_matches('"');
        (!value.is_empty()).then(|| value.to_string())
    };
    let deployment = [
        ("IPHONEOS", "iOS"),
        ("MACOSX", "macOS"),
        ("TVOS", "tvOS"),
        ("WATCHOS", "watchOS"),
    ]
    .into_iter()
    .find_map(|(key, platform)| {
        Some(format!(
            "{platform} {}",
            setting(&format!("{key}_DEPLOYMENT_TARGET"))?
        ))
    });
    let has = |product: &str| text.contains(&format!("productType = \"com.apple.product-type.{product}\""));
    push(
        &mut more,
        "Target 數",
        Some(number(count("isa = PBXNativeTarget") as u64)),
    );
    push(&mut more, "Swift 版本", setting("SWIFT_VERSION"));
    push(&mut more, "部署目標", deployment);
    let configurations = count("isa = XCBuildConfiguration");
    push(
        &mut more,
        "配置數",
        (configurations > 0).then(|| number(configurations as u64)),
    );
    push(&mut more, "組織名稱", setting("ORGANIZATIONNAME"));
    push(
        &mut more,
        "單元測試",
        has("bundle.unit-test").then(|| "是".to_string()),
    );
    push(
        &mut more,
        "UI 測試",
        has("bundle.ui-testing").then(|| "是".to_string()),
    );
    block("Xcode 專案", BLUE, vec![fields(more, 2)])
}

/// A 3D model's vertices, faces, meshes and materials.
pub(super) fn model_block(path: &Path, meta: &std::fs::Metadata, ext: &str) -> Option<Block> {
    let mut more = Vec::new();
    match ext {
        "obj" => {
            let (text, _) = text_of(path, meta)?;
            let mut materials = std::collections::HashSet::new();
            let (mut vertices, mut faces, mut meshes) = (0u64, 0u64, 0u64);
            let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
            for line in text.lines() {
                let mut words = line.split_whitespace();
                match words.next() {
                    Some("v") => {
                        vertices += 1;
                        for (axis, word) in words.take(3).enumerate() {
                            if let Ok(value) = word.parse::<f64>() {
                                low[axis] = low[axis].min(value);
                                high[axis] = high[axis].max(value);
                            }
                        }
                    }
                    Some("f") => faces += 1,
                    Some("o" | "g") => meshes += 1,
                    Some("usemtl") => {
                        materials.insert(words.next().unwrap_or_default().to_string());
                    }
                    _ => {}
                }
            }
            push(&mut more, "格式", Some("Wavefront OBJ".into()));
            push(&mut more, "頂點數", Some(number(vertices)));
            push(&mut more, "面數", Some(number(faces)));
            push(&mut more, "網格數", Some(number(meshes.max(1))));
            push(&mut more, "材質數", Some(number(materials.len() as u64)));
            if vertices > 0 {
                let size: Vec<String> = (0..3)
                    .map(|axis| format!("{:.2}", high[axis] - low[axis]))
                    .collect();
                push_wide(&mut more, "邊界框", Some(size.join(" × ")));
            }
        }
        "stl" => {
            let start = first_bytes(path, 84);
            let ascii = start.starts_with(b"solid") && meta.len() as usize != 84 + 50 * triangles(&start);
            let faces = if ascii {
                let (text, _) = text_of(path, meta)?;
                text.matches("facet normal").count() as u64
            } else {
                triangles(&start) as u64
            };
            push(
                &mut more,
                "格式",
                Some(if ascii { "STL (ASCII)" } else { "STL" }.into()),
            );
            push(&mut more, "頂點數", Some(number(faces * 3)));
            push(&mut more, "面數", Some(number(faces)));
        }
        "gltf" | "glb" => {
            let bytes = (meta.len() <= (read_limit() * 8).min(UNPROTECTED_LIMIT))
                .then(|| std::fs::read(path).ok())
                .flatten()?;
            let json: Value = if ext == "glb" {
                let length = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?) as usize;
                serde_json::from_slice(bytes.get(20..20 + length)?).ok()?
            } else {
                serde_json::from_slice(&bytes).ok()?
            };
            let count = |key: &str| json[key].as_array().map_or(0, Vec::len) as u64;
            let accessors = json["accessors"].as_array().cloned().unwrap_or_default();
            let vertices: u64 = json["meshes"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|mesh| mesh["primitives"].as_array().cloned().unwrap_or_default())
                .filter_map(|primitive| {
                    accessors.get(primitive["attributes"]["POSITION"].as_u64()? as usize)?["count"].as_u64()
                })
                .sum();
            push(
                &mut more,
                "格式",
                Some(if ext == "glb" { "glTF (二進位)" } else { "glTF" }.into()),
            );
            push(&mut more, "頂點數", Some(number(vertices)));
            push(&mut more, "網格數", Some(number(count("meshes"))));
            push(&mut more, "材質數", Some(number(count("materials"))));
            push(
                &mut more,
                "動畫數",
                (count("animations") > 0).then(|| number(count("animations"))),
            );
            push(&mut more, "骨架", Some(yes_no(count("skins") > 0)));
        }
        _ => return None,
    }
    block("3D 模型", ORANGE, vec![fields(more, 2)])
}

pub(super) fn triangles(start: &[u8]) -> usize {
    start.get(80..84).map_or(0, |count| {
        u32::from_le_bytes(count.try_into().expect("4 bytes")) as usize
    })
}

/// An SVG's or EPS's size, its maker and how much it draws.
pub(super) fn vector_block(path: &Path, meta: &std::fs::Metadata, ext: &str) -> Option<Block> {
    let (text, _) = text_of(path, meta)?;
    let mut more = Vec::new();
    if ext == "eps" || ext == "ps" || text.starts_with("%!") {
        let comment = |name: &str| {
            text.lines()
                .take(200)
                .find_map(|line| line.strip_prefix(name).map(|value| value.trim().to_string()))
        };
        push(&mut more, "格式", Some("EPS".into()));
        push(
            &mut more,
            "尺寸",
            comment("%%BoundingBox:").map(|bounds| {
                let numbers: Vec<f64> = bounds
                    .split_whitespace()
                    .filter_map(|word| word.parse().ok())
                    .collect();
                match numbers[..] {
                    [left, bottom, right, top] => format!("{:.0} × {:.0} pt", right - left, top - bottom),
                    _ => bounds,
                }
            }),
        );
        push(&mut more, "建立者", comment("%%Creator:"));
        push(
            &mut more,
            "版本",
            text.lines()
                .next()
                .and_then(|line| line.strip_prefix("%!"))
                .map(String::from),
        );
    } else {
        let open = text.find("<svg")?;
        let tag = &text[open..open + text[open..].find('>')?];
        let attributes = attributes(tag);
        let attribute = |name: &str| value_of(&attributes, name).map(String::from);
        push(&mut more, "格式", Some("SVG".into()));
        push(
            &mut more,
            "尺寸",
            attribute("width")
                .zip(attribute("height"))
                .map(|(width, height)| format!("{width} × {height}")),
        );
        push(&mut more, "視圖框", attribute("viewBox"));
        push(
            &mut more,
            "元素數",
            Some(number(
                text.match_indices('<')
                    .filter(|(at, _)| {
                        text[at + 1..].starts_with(|character: char| character.is_ascii_alphabetic())
                    })
                    .count() as u64,
            )),
        );
        let creator = attribute("inkscape:version")
            .map(|version| {
                format!(
                    "Inkscape {}",
                    version.split_whitespace().next().unwrap_or_default()
                )
            })
            .or_else(|| {
                let at = text.find("Generator: ")? + "Generator: ".len();
                Some(text[at..].split([',', '-']).next()?.trim().to_string())
            });
        push(&mut more, "建立者", creator);
        push(&mut more, "版本", attribute("version"));
    }
    block("向量圖形", ORANGE, vec![fields(more, 2)])
}

/// A Photoshop document's size, colour, depth and layers, from its header.
pub(super) fn psd_block(path: &Path) -> Option<Block> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 26];
    file.read_exact(&mut header).ok()?;
    if &header[..4] != b"8BPS" {
        return None;
    }
    let u16_at = |bytes: &[u8], at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    let u32_at = |bytes: &[u8], at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    let (height, width) = (u32_at(&header, 14), u32_at(&header, 18));
    let depth = u16_at(&header, 22);
    let mode = match u16_at(&header, 24) {
        0 => "點陣圖",
        1 => "灰階",
        2 => "索引色",
        3 => "RGB",
        4 => "CMYK",
        7 => "多重色版",
        8 => "雙色調",
        9 => "Lab",
        _ => "其他",
    };
    // Past the colour table and the image resources, the layers' section starts with its
    // length, then the layer list's, then how many layers; a negative count says the first
    // alpha channel is the merged picture's transparency.
    let skip = |file: &mut std::fs::File| -> Option<()> {
        let mut length = [0u8; 4];
        file.read_exact(&mut length).ok()?;
        std::io::Seek::seek(
            file,
            std::io::SeekFrom::Current(i64::from(u32::from_be_bytes(length))),
        )
        .ok()?;
        Some(())
    };
    let layers = (|| {
        skip(&mut file)?;
        skip(&mut file)?;
        let mut section = [0u8; 10];
        file.read_exact(&mut section).ok()?;
        Some(i16::from_be_bytes([section[8], section[9]]))
    })();
    let mut more = Vec::new();
    push(&mut more, "尺寸", Some(format!("{width} × {height}")));
    push(
        &mut more,
        "圖層數",
        layers.map(|layers| layers.unsigned_abs().to_string()),
    );
    push(&mut more, "色彩模式", Some(mode.into()));
    push(&mut more, "位元深度", Some(format!("{depth} bit")));
    push(&mut more, "透明度", layers.map(|layers| yes_no(layers < 0)));
    block("PSD", BLUE, vec![fields(more, 2)])
}
