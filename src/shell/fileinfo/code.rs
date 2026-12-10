//! Text read for what it is: Markdown, HTML, subtitles, configuration and code, and the
//! state of a repository.

use super::*;

pub(super) fn markdown_block(text: &str, _encoding: &str) -> Option<Block> {
    let (frontmatter, body) = frontmatter(text);
    let front_title = frontmatter.as_ref().and_then(|(_, front)| {
        front.lines().find_map(|line| {
            let value = line
                .trim()
                .strip_prefix("title")?
                .trim_start()
                .strip_prefix([':', '='])?;
            Some(value.trim().trim_matches(['"', '\'', ',']).to_string())
        })
    });
    let (mut headings, mut fences, mut links, mut images) = (0u64, 0u64, 0u64, 0u64);
    let mut first_heading = None;
    let mut in_code = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fences += 1;
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix('#') {
            let heading = heading.trim_start_matches('#');
            if heading.starts_with(' ') {
                headings += 1;
                if first_heading.is_none() && !trimmed.starts_with("##") {
                    first_heading = Some(heading.trim().to_string());
                }
            }
        }
        images += line.matches("![").count() as u64;
        links += line.matches("](").count() as u64;
    }
    let format = frontmatter.as_ref().map(|(format, _)| *format);
    block(
        "Markdown",
        MINT,
        vec![
            title(
                front_title.or(first_heading),
                15.0,
                None,
                Some(match format {
                    Some(format) => format!("{format} frontmatter"),
                    None => "沒有 frontmatter".into(),
                }),
            ),
            specs(specs_first_colored(vec![
                spec(Some(number(word_count(body))), "字數", false),
                spec(Some(number(headings)), "標題數", false),
                spec(Some(number(links.saturating_sub(images))), "連結數", false),
                spec(Some(number(images)), "圖片數", false),
                spec(Some(number(fences / 2)), "程式碼區塊", false),
            ])),
        ],
    )
}

/// The frontmatter at the start of a Markdown file, its format and text, and the rest.
pub(super) fn frontmatter(text: &str) -> (Option<(&'static str, &str)>, &str) {
    for (fence, format) in [("---", "YAML"), ("+++", "TOML")] {
        if let Some(rest) = text.strip_prefix(fence).and_then(|rest| rest.strip_prefix('\n')) {
            if let Some(end) = rest.find(&format!("\n{fence}")) {
                let after = &rest[end + 1 + fence.len()..];
                return (Some((format, &rest[..end])), after);
            }
        }
    }
    if text.starts_with('{') {
        if let Some(end) = text.find("\n}") {
            return (Some(("JSON", &text[..end + 2])), &text[end + 2..]);
        }
    }
    (None, text)
}

/// Words as a word processor counts them: runs of letters, and each CJK character.
pub(super) fn word_count(text: &str) -> u64 {
    let mut count = 0;
    let mut in_word = false;
    for character in text.chars() {
        let cjk = matches!(u32::from(character), 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff);
        if cjk {
            count += 1;
            in_word = false;
        } else if character.is_alphanumeric() {
            if !in_word {
                count += 1;
            }
            in_word = true;
        } else {
            in_word = false;
        }
    }
    count
}

/// A tag's attributes, as name and value.
pub(super) fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = tag;
    while let Some(equals) = rest.find('=') {
        let name = rest[..equals]
            .split_whitespace()
            .last()
            .unwrap_or_default()
            .to_string();
        let after = rest[equals + 1..].trim_start();
        let (value, next) = match after.chars().next() {
            Some(quote @ ('"' | '\'')) => match after[1..].find(quote) {
                Some(end) => (&after[1..end + 1], &after[end + 2..]),
                None => (&after[1..], ""),
            },
            _ => {
                let end = after
                    .find(|character: char| character.is_whitespace() || character == '>')
                    .unwrap_or(after.len());
                (&after[..end], &after[end..])
            }
        };
        found.push((name.to_lowercase(), value.to_string()));
        rest = next;
    }
    found
}

pub(super) fn value_of<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

pub(super) fn html_block(text: &str, _encoding: &str) -> Option<Block> {
    // ASCII alone, so that its offsets are the text's: `İ` lowercases to three bytes.
    let lower = text.to_ascii_lowercase();
    let title = lower.find("<title").and_then(|open| {
        let start = open + lower[open..].find('>')? + 1;
        let end = start + lower[start..].find("</title")?;
        Some(strip_tags(&text[start..end]))
    });
    let mut metas: Vec<Vec<(String, String)>> = Vec::new();
    for (open, _) in lower.match_indices("<meta") {
        if let Some(end) = text[open..].find('>') {
            metas.push(attributes(&text[open + 5..open + end]));
        }
    }
    let meta = |name: &str| -> Option<String> {
        metas.iter().find_map(|attributes| {
            let named = value_of(attributes, "name").or_else(|| value_of(attributes, "property"))?;
            named
                .eq_ignore_ascii_case(name)
                .then(|| value_of(attributes, "content").map(String::from))
                .flatten()
        })
    };
    let charset = metas
        .iter()
        .find_map(|attributes| value_of(attributes, "charset").map(String::from))
        .or_else(|| {
            metas.iter().find_map(|attributes| {
                let content = value_of(attributes, "content")?.to_lowercase();
                Some(content.split("charset=").nth(1)?.trim().to_uppercase())
            })
        });
    let language = lower.find("<html").and_then(|open| {
        let end = open + lower[open..].find('>')?;
        value_of(&attributes(&text[open + 5..end]), "lang").map(String::from)
    });
    let mut more = Vec::new();
    push_wide(&mut more, "標題", title);
    push_wide(&mut more, "描述", meta("description"));
    push(&mut more, "字元集", charset);
    push(&mut more, "語言", language);
    push_wide(&mut more, "OG 標題", meta("og:title"));
    push_wide(&mut more, "OG 描述", meta("og:description"));
    push_wide(&mut more, "OG 圖片", meta("og:image"));
    push(&mut more, "Twitter Card", meta("twitter:card"));
    push_wide(&mut more, "關鍵字", meta("keywords"));
    push(&mut more, "作者", meta("author"));
    block("HTML", ORANGE, vec![fields(more, 2)])
}

pub(super) fn subtitle_block(text: &str, encoding: &str, ext: &str) -> Option<Block> {
    let ass = matches!(ext, "ass" | "ssa") || text.contains("[Script Info]");
    let (entries, last_end, formatted) = if ass {
        let dialogue: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("Dialogue:"))
            .collect();
        let end = dialogue
            .last()
            .and_then(|line| line.split(',').nth(2))
            .map(str::to_string);
        (dialogue.len(), end, true)
    } else {
        let cues: Vec<&str> = text.lines().filter(|line| line.contains("-->")).collect();
        let end = cues
            .last()
            .and_then(|line| line.split("-->").nth(1))
            .and_then(|end| end.split_whitespace().next())
            .map(str::to_string);
        let formatted = ["<i>", "<b>", "<u>", "<font", "{\\"]
            .iter()
            .any(|mark| text.contains(mark));
        (cues.len(), end, formatted)
    };
    let duration = last_end.and_then(|end| {
        let parts: Vec<f64> = end
            .replace(',', ".")
            .split(':')
            .filter_map(|part| part.trim().parse().ok())
            .collect();
        match parts[..] {
            [hours, minutes, seconds] => Some(hours * 3600.0 + minutes * 60.0 + seconds),
            [minutes, seconds] => Some(minutes * 60.0 + seconds),
            _ => None,
        }
    });
    let mut more = Vec::new();
    push(
        &mut more,
        "格式",
        Some(
            match ext {
                "vtt" => "WebVTT",
                "ass" => "ASS",
                "ssa" => "SSA",
                _ if ass => "ASS",
                _ => "SubRip",
            }
            .into(),
        ),
    );
    push(&mut more, "編碼", Some(encoding.into()));
    push(&mut more, "條目數", Some(number(entries as u64)));
    push(&mut more, "時長", duration.map(duration_text));
    push(
        &mut more,
        "語言",
        text.lines().take(20).find_map(|line| {
            line.strip_prefix("Language:")
                .map(|language| language.trim().to_string())
        }),
    );
    push(&mut more, "格式化", Some(yes_no(formatted)));
    block("字幕", GREEN, vec![fields(more, 2)])
}

pub(super) fn config_block(text: &str, encoding: &str, ext: &str) -> Option<Block> {
    fn json_shape(value: &Value) -> (u64, u64) {
        match value {
            Value::Object(map) => map.values().fold((map.len() as u64, 1), |(keys, depth), value| {
                let (inner_keys, inner_depth) = json_shape(value);
                (keys + inner_keys, depth.max(inner_depth + 1))
            }),
            Value::Array(items) => items.iter().fold((0, 1), |(keys, depth), value| {
                let (inner_keys, inner_depth) = json_shape(value);
                (keys + inner_keys, depth.max(inner_depth + 1))
            }),
            _ => (0, 0),
        }
    }
    fn toml_shape(value: &toml::Value) -> (u64, u64) {
        match value {
            toml::Value::Table(table) => {
                table
                    .values()
                    .fold((table.len() as u64, 1), |(keys, depth), value| {
                        let (inner_keys, inner_depth) = toml_shape(value);
                        (keys + inner_keys, depth.max(inner_depth + 1))
                    })
            }
            toml::Value::Array(items) => items.iter().fold((0, 1), |(keys, depth), value| {
                let (inner_keys, inner_depth) = toml_shape(value);
                (keys + inner_keys, depth.max(inner_depth + 1))
            }),
            _ => (0, 0),
        }
    }
    let commented = |marks: &[&str]| {
        text.lines()
            .any(|line| marks.iter().any(|mark| line.trim_start().starts_with(mark)))
    };
    let (format, valid, shape, comments) = match ext {
        "json" => {
            let parsed: Result<Value, _> = serde_json::from_str(text);
            (
                "JSON",
                Some(parsed.is_ok()),
                parsed.ok().map(|value| json_shape(&value)),
                false,
            )
        }
        "toml" => {
            let parsed: Result<toml::Value, _> = text.parse();
            (
                "TOML",
                Some(parsed.is_ok()),
                parsed.ok().map(|value| toml_shape(&value)),
                commented(&["#"]),
            )
        }
        "yaml" | "yml" => {
            // shortcut: YAML is counted line by line, not parsed; add a parser if its
            // keys or validity turn out to matter.
            let keys = text
                .lines()
                .filter(|line| {
                    let line = line.trim_start().trim_start_matches("- ");
                    !line.starts_with('#')
                        && line
                            .split_once(':')
                            .is_some_and(|(key, _)| !key.is_empty() && !key.contains(' '))
                })
                .count() as u64;
            let depth = text
                .lines()
                .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
                .map(|line| (line.len() - line.trim_start().len()) as u64 / 2 + 1)
                .max()
                .unwrap_or(0);
            ("YAML", None, Some((keys, depth)), commented(&["#"]))
        }
        _ => {
            let keys = text
                .lines()
                .filter(|line| !line.trim_start().starts_with(['#', ';']) && line.contains('='))
                .count() as u64;
            let sections = text.lines().any(|line| line.trim_start().starts_with('['));
            (
                "INI",
                None,
                Some((keys, 1 + u64::from(sections))),
                commented(&["#", ";"]),
            )
        }
    };
    let mut more = Vec::new();
    push(&mut more, "格式", Some(format.into()));
    push(&mut more, "有效", valid.map(yes_no));
    push(&mut more, "鍵值數", shape.map(|(keys, _)| number(keys)));
    push(&mut more, "深度", shape.map(|(_, depth)| depth.to_string()));
    push(&mut more, "註解", (format != "JSON").then(|| yes_no(comments)));
    push(&mut more, "編碼", Some(encoding.into()));
    block("設定檔", ORANGE, vec![fields(more, 2)])
}

/// The language a source file is in, by its name, with how it starts a comment line and
/// a comment block.
pub(super) struct Language {
    pub(super) name: &'static str,
    pub(super) line: &'static [&'static str],
    pub(super) block: Option<(&'static str, &'static str)>,
}

pub(super) fn language(path: &Path) -> Option<Language> {
    const C: Option<(&str, &str)> = Some(("/*", "*/"));
    let file_name = path.file_name()?.to_string_lossy().to_lowercase();
    let ext = extension(path);
    let (name, line, block): (&str, &[&str], _) = match (file_name.as_str(), ext.as_str()) {
        ("makefile" | "gnumakefile", _) | (_, "mk") => ("Makefile", &["#"], None),
        ("dockerfile", _) | (_, "dockerfile") => ("Dockerfile", &["#"], None),
        ("cmakelists.txt", _) | (_, "cmake") => ("CMake", &["#"], None),
        (_, "rs") => ("Rust", &["//"], C),
        (_, "c" | "h") => ("C", &["//"], C),
        (_, "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx") => ("C++", &["//"], C),
        (_, "cs") => ("C#", &["//"], C),
        (_, "java") => ("Java", &["//"], C),
        (_, "kt" | "kts") => ("Kotlin", &["//"], C),
        (_, "swift") => ("Swift", &["//"], C),
        (_, "go") => ("Go", &["//"], C),
        (_, "js" | "mjs" | "cjs") => ("JavaScript", &["//"], C),
        (_, "jsx") => ("JSX", &["//"], C),
        (_, "ts" | "mts" | "cts") => ("TypeScript", &["//"], C),
        (_, "tsx") => ("TSX", &["//"], C),
        (_, "py" | "pyw") => ("Python", &["#"], None),
        (_, "rb") => ("Ruby", &["#"], None),
        (_, "php") => ("PHP", &["//", "#"], C),
        (_, "sh" | "bash" | "zsh" | "ksh") => ("Shell", &["#"], None),
        (_, "fish") => ("Fish", &["#"], None),
        (_, "pl" | "pm") => ("Perl", &["#"], None),
        (_, "lua") => ("Lua", &["--"], Some(("--[[", "]]"))),
        (_, "r") => ("R", &["#"], None),
        (_, "scala" | "sc") => ("Scala", &["//"], C),
        (_, "dart") => ("Dart", &["//"], C),
        (_, "m" | "mm") => ("Objective-C", &["//"], C),
        (_, "sql") => ("SQL", &["--"], C),
        (_, "hs") => ("Haskell", &["--"], Some(("{-", "-}"))),
        (_, "ex" | "exs") => ("Elixir", &["#"], None),
        (_, "erl" | "hrl") => ("Erlang", &["%"], None),
        (_, "clj" | "cljs" | "edn") => ("Clojure", &[";"], None),
        (_, "el" | "lisp" | "scm") => ("Lisp", &[";"], None),
        (_, "vim") => ("Vim script", &["\""], None),
        (_, "css") => ("CSS", &[], C),
        (_, "scss" | "sass" | "less") => ("SCSS", &["//"], C),
        (_, "vue") => ("Vue", &["//"], Some(("<!--", "-->"))),
        (_, "svelte") => ("Svelte", &["//"], Some(("<!--", "-->"))),
        (_, "zig") => ("Zig", &["//"], None),
        (_, "nim") => ("Nim", &["#"], Some(("#[", "]#"))),
        (_, "ml" | "mli") => ("OCaml", &[], Some(("(*", "*)"))),
        (_, "fs" | "fsx") => ("F#", &["//"], Some(("(*", "*)"))),
        (_, "jl") => ("Julia", &["#"], Some(("#=", "=#"))),
        (_, "ps1" | "psm1") => ("PowerShell", &["#"], Some(("<#", "#>"))),
        (_, "groovy" | "gradle") => ("Groovy", &["//"], C),
        (_, "asm" | "s") => ("Assembly", &[";", "#"], None),
        (_, "v" | "sv") => ("Verilog", &["//"], C),
        (_, "vhd" | "vhdl") => ("VHDL", &["--"], None),
        (_, "tex" | "sty") => ("LaTeX", &["%"], None),
        (_, "gd") => ("GDScript", &["#"], None),
        (_, "proto") => ("Protocol Buffers", &["//"], C),
        (_, "graphql" | "gql") => ("GraphQL", &["#"], None),
        (_, "xml" | "xsd" | "xsl") => ("XML", &[], Some(("<!--", "-->"))),
        (_, "slint") => ("Slint", &["//"], C),
        (_, "glsl" | "vert" | "frag" | "wgsl") => ("Shader", &["//"], C),
        _ => return None,
    };
    Some(Language { name, line, block })
}

/// Lines of code, comments and blank lines, with the language and encoding.
pub(super) fn code_block(text: &str, encoding: &str, language: &Language) -> Option<Block> {
    let (mut code, mut comments, mut blank) = (0u64, 0u64, 0u64);
    let mut in_block: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(end) = in_block {
            comments += 1;
            if trimmed.contains(end) {
                in_block = None;
            }
        } else if trimmed.is_empty() {
            blank += 1;
        } else if language.line.iter().any(|mark| trimmed.starts_with(mark)) {
            comments += 1;
        } else if let Some((start, end)) = language.block.filter(|(start, _)| trimmed.starts_with(start)) {
            comments += 1;
            if !trimmed[start.len()..].contains(end) {
                in_block = Some(end);
            }
        } else {
            code += 1;
        }
    }
    let total = code + comments + blank;
    block(
        "程式碼",
        CYAN,
        vec![
            Some(Part::Hero {
                value: Some(number(total)),
                unit: Some("行".into()),
                trailing: Some(format!("{} · {encoding}", language.name)),
                small: false,
            }),
            (total > 0).then(|| {
                Part::Segments(vec![
                    (code as f64, Shade::Accent),
                    (comments as f64, Shade::Fill),
                    (blank as f64, Shade::Track),
                ])
            }),
            fields(
                vec![
                    Field {
                        label: "程式碼".into(),
                        value: number(code),
                        wide: false,
                    },
                    Field {
                        label: "註解".into(),
                        value: number(comments),
                        wide: false,
                    },
                    Field {
                        label: "空白".into(),
                        value: number(blank),
                        wide: false,
                    },
                ],
                3,
            ),
        ],
    )
}

/// A read-only git command in `folder`, with what would start programs off and no lock
/// taken.
pub(super) fn git(folder: &Path, args: &[&str]) -> Option<String> {
    let mut all: Vec<&OsStr> = [
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "log.showSignature=false",
        "-C",
    ]
    .map(OsStr::new)
    .to_vec();
    all.push(folder.as_os_str());
    all.extend(args.iter().map(OsStr::new));
    run("git", &all)
}

/// A repository's branch, whether it has uncommitted changes, its commits and remote.
pub(super) fn git_block(folder: &Path) -> Option<Block> {
    if !folder.join(".git").exists() {
        return None;
    }
    // The repository's own settings are someone else's: they can name programs `status`
    // starts, as a file system monitor or a filter. Without them, status is not asked.
    let config = git(folder, &["config", "--list", "--show-scope", "--includes"]);
    let entries: Vec<(String, String, String)> = config
        .as_deref()
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (scope, pair) = line.split_once('\t')?;
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((scope.to_string(), key.to_lowercase(), value.to_string()))
        })
        .collect();
    let starts_programs = config.is_none()
        || entries.iter().any(|(scope, key, _)| {
            (scope == "local" || scope == "worktree")
                && (key.starts_with("filter.") || key == "core.fsmonitor")
        });
    let remote = entries
        .iter()
        .rev()
        .find(|(_, key, _)| key == "remote.origin.url")
        .map(|(_, _, value)| value.clone());
    let (mut branch, mut changed) = (None, None);
    if let Some(status) = (!starts_programs)
        .then(|| {
            git(
                folder,
                &["status", "--porcelain=v2", "--branch", "--ignore-submodules"],
            )
        })
        .flatten()
    {
        branch = status
            .lines()
            .find_map(|line| line.strip_prefix("# branch.head "))
            .filter(|head| *head != "(detached)")
            .map(String::from);
        changed = Some(status.lines().any(|line| !line.starts_with('#')));
    }
    branch = branch.or_else(|| {
        git(folder, &["branch", "--show-current"])
            .map(|branch| branch.trim().to_string())
            .filter(|branch| !branch.is_empty())
    });
    let refs = git(folder, &["for-each-ref", "--format=%(refname)"]).unwrap_or_default();
    let branches = refs
        .lines()
        .filter(|name| name.starts_with("refs/heads/") || name.starts_with("refs/remotes/"))
        .count();
    let tags = refs.lines().filter(|name| name.starts_with("refs/tags/")).count();
    let commits =
        git(folder, &["rev-list", "--count", "HEAD"]).and_then(|count| count.trim().parse::<u64>().ok());
    let last = git(folder, &["log", "-1", "--format=%ci|%s"]).and_then(|log| {
        let (date, message) = log.trim().split_once('|')?;
        Some(Field {
            label: format!("最後提交 · {}", date_text(date)),
            value: message.to_string(),
            wide: true,
        })
    });
    let mut remote_field = Vec::new();
    push_wide(&mut remote_field, "遠端", remote);
    block(
        "Git",
        ORANGE,
        vec![
            (branch.is_some() || changed.is_some()).then(|| Part::Hero {
                value: branch,
                unit: None,
                trailing: changed.map(|changed| {
                    if changed {
                        "有未提交的變更"
                    } else {
                        "沒有未提交的變更"
                    }
                    .into()
                }),
                small: true,
            }),
            last.map(|last| Part::Fields(vec![last], 1)),
            specs(
                [
                    spec(commits.map(number), "提交數", false),
                    spec(Some(number(branches as u64)), "分支數", false),
                    spec(Some(number(tags as u64)), "標籤數", false),
                ]
                .into_iter()
                .flatten()
                .collect(),
            ),
            fields(remote_field, 1),
        ],
    )
}
