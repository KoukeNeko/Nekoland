//! What photos, video and sound hold, as exiftool and ffprobe tell it.

use super::*;

/// exiftool's tags of the file, by name.
pub(super) fn exiftool(path: &Path) -> Option<serde_json::Map<String, Value>> {
    let output = run(
        "exiftool",
        &[
            "-j".as_ref(),
            "-api".as_ref(),
            "largefilesupport=1".as_ref(),
            path.as_os_str(),
        ],
    )?;
    let mut tags: Vec<serde_json::Map<String, Value>> = serde_json::from_str(&output).ok()?;
    tags.pop()
}

pub(super) fn tag(tags: &serde_json::Map<String, Value>, names: &[&str]) -> Option<String> {
    // A font's names come in languages, as `FontFamily-en-US`; any of them will do.
    let named = |name: &str| {
        tags.get(name).or_else(|| {
            tags.iter()
                .find(|(key, _)| key.strip_prefix(name).is_some_and(|rest| rest.starts_with('-')))
                .map(|(_, value)| value)
        })
    };
    names.iter().find_map(|name| match named(name)? {
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::Array(items) => Some(
            items
                .iter()
                .map(|item| item.as_str().map_or_else(|| item.to_string(), String::from))
                .collect::<Vec<_>>()
                .join(", "),
        ),
        _ => None,
    })
}

pub(super) fn tag_number(tags: &serde_json::Map<String, Value>, name: &str) -> Option<u64> {
    match tags.get(name)? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// A photo's camera, lens and exposure, when and where it was taken, and its pixels.
pub(super) fn photo_block(path: &Path) -> (Option<Block>, Option<(u64, u64)>) {
    let tags = exiftool(path).unwrap_or_default();
    let frame = match (tag_number(&tags, "ImageWidth"), tag_number(&tags, "ImageHeight")) {
        (Some(width), Some(height)) if width > 0 && height > 0 => Some((width, height)),
        _ => gdk_pixbuf::Pixbuf::file_info(path)
            .map(|(_, width, height)| (width as u64, height as u64))
            .filter(|(width, height)| *width > 0 && *height > 0),
    };
    // `Canon EOS R5` names its maker already; `ILCE-7M4` does not, so `SONY` goes before it.
    let brand = tag(&tags, &["Make"]).filter(|make| !make.is_empty());
    let camera = tag(&tags, &["Model"]).map(|model| match brand {
        Some(make)
            if !model
                .to_lowercase()
                .contains(&make.split(' ').next().unwrap_or_default().to_lowercase()) =>
        {
            format!("{make} {model}")
        }
        _ => model,
    });
    let lens = tag(&tags, &["LensModel", "LensID", "Lens"]);
    let exposure = vec![
        spec(tag(&tags, &["FocalLength"]), "焦距", true),
        spec(tag(&tags, &["FNumber"]).map(|f| format!("ƒ/{f}")), "光圈", true),
        spec(
            tag(&tags, &["ExposureTime", "ShutterSpeed"]).map(|time| format!("{time} s")),
            "快門",
            true,
        ),
        spec(tag(&tags, &["ISO"]), "ISO", true),
    ];
    let mut details = Vec::new();
    push(
        &mut details,
        "拍攝",
        tag(&tags, &["DateTimeOriginal", "CreateDate"]).map(|date| date_text(&date)),
    );
    push(&mut details, "位置", tag(&tags, &["GPSPosition"]));
    push(&mut details, "創作工具", tag(&tags, &["CreatorTool", "Software"]));
    push(
        &mut details,
        "色彩描述檔",
        tag(&tags, &["ProfileDescription", "ICCProfileName"]),
    );
    push(
        &mut details,
        "色彩空間",
        tag(&tags, &["ColorSpace", "ColorSpaceData"]),
    );
    push(
        &mut details,
        "位元深度",
        tag(&tags, &["BitsPerSample", "BitDepth"]).map(|bits| {
            let bits = bits.split([' ', ',']).next().unwrap_or_default().to_string();
            format!("{bits}-bit")
        }),
    );
    push(
        &mut details,
        "HDR 增益圖",
        tags.contains_key("HDRGainMapVersion").then(|| yes_no(true)),
    );
    push_wide(&mut details, "標題", tag(&tags, &["Headline", "Title"]));
    push(
        &mut details,
        "創作者",
        tag(&tags, &["Creator", "Artist", "By-line"]),
    );
    push(
        &mut details,
        "版權",
        tag(&tags, &["Copyright", "Rights", "CopyrightNotice"]),
    );
    push(
        &mut details,
        "評分",
        tag_number(&tags, "Rating")
            .filter(|rating| *rating > 0)
            .map(|rating| {
                let rating = rating.min(5) as usize;
                "★".repeat(rating) + &"☆".repeat(5 - rating)
            }),
    );
    push_wide(&mut details, "關鍵字", tag(&tags, &["Keywords", "Subject"]));
    push_wide(
        &mut details,
        "描述",
        tag(&tags, &["Description", "ImageDescription", "Caption-Abstract"]),
    );
    let block = block(
        "照片",
        YELLOW,
        vec![
            title(camera, 13.0, None, lens),
            specs(exposure.into_iter().flatten().collect()),
            fields(details, 2),
        ],
    );
    (block, frame)
}

/// A video's length, picture, codec and tracks, or a song's title, artist and sound.
pub(super) fn media_block(path: &Path, video: bool) -> Option<Block> {
    let output = run(
        "ffprobe",
        &[
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_chapters",
        ]
        .map(OsStr::new)
        .into_iter()
        .chain([path.as_os_str()])
        .collect::<Vec<_>>(),
    )?;
    let probe: Value = serde_json::from_str(&output).ok()?;
    let format = &probe["format"];
    let streams = probe["streams"].as_array().cloned().unwrap_or_default();
    let of_type = |kind: &str| -> Vec<&Value> {
        streams
            .iter()
            .filter(|stream| stream["codec_type"] == kind)
            // A song's cover is a picture stream too.
            .filter(|stream| stream["disposition"]["attached_pic"] != 1)
            .collect()
    };
    let duration = probe_number(&format["duration"]).filter(|seconds| *seconds > 0.0);
    let bitrate = probe_number(&format["bit_rate"]).filter(|bits| *bits > 0.0);

    if !video {
        let audio = of_type("audio");
        return audio_block(format, audio.first()?, duration, bitrate);
    }
    video_block(&probe, &streams, &of_type("video"), duration, bitrate)
}

/// A number ffprobe gave, which it writes as text or as a number.
pub(super) fn probe_number(value: &Value) -> Option<f64> {
    value
        .as_str()
        .and_then(|text| text.parse::<f64>().ok())
        .or(value.as_f64())
}

/// The tag `name` of what ffprobe read of a file's `format`, whatever its case.
pub(super) fn probe_tag(format: &Value, name: &str) -> Option<String> {
    format["tags"].as_object()?.iter().find_map(|(key, value)| {
        key.eq_ignore_ascii_case(name)
            .then(|| value.as_str().map(str::trim).map(String::from))
            .flatten()
    })
}

/// A song's title, artist and sound, from what ffprobe read of its `format` and of its
/// `sound` stream.
pub(super) fn audio_block(format: &Value, sound: &Value, duration: Option<f64>, bitrate: Option<f64>) -> Option<Block> {
    let tags = |name: &str| probe_tag(format, name);
    let channels = sound["channels"].as_u64().map(|channels| match channels {
        1 => "單聲道".to_string(),
        2 => "立體聲".to_string(),
        _ => sound["channel_layout"]
            .as_str()
            .map_or_else(|| channels.to_string(), String::from),
    });
    let rate = probe_number(&sound["sample_rate"]).map(|rate| format!("{} kHz", rate / 1000.0));
    let album = [
        tags("album"),
        tags("date").map(|date| date.chars().take(4).collect()),
        tags("genre"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let mut more = Vec::new();
    push(&mut more, "專輯演出者", tags("album_artist"));
    block(
        "音訊",
        PINK,
        vec![
            title(tags("title"), 16.0, tags("artist"), Some(album)),
            specs(
                [
                    spec(duration.map(duration_text), "時長", false),
                    spec(bitrate.map(bitrate_text), "位元率", false),
                    spec(rate, "取樣率", false),
                    spec(channels, "聲道", false),
                ]
                .into_iter()
                .flatten()
                .collect(),
            ),
            fields(more, 2),
        ],
    )
}

/// The high dynamic range a video's `picture` stream is in, by its `transfer` function or
/// Dolby Vision's own data.
pub(super) fn hdr_name(picture: &Value, transfer: &str) -> Option<&'static str> {
    let dolby = picture["side_data_list"].as_array().is_some_and(|data| {
        data.iter().any(|side| {
            side["side_data_type"]
                .as_str()
                .is_some_and(|kind| kind.contains("DOVI"))
        })
    });
    if dolby {
        Some("Dolby Vision")
    } else {
        match transfer {
            "smpte2084" => Some("HDR10"),
            "arib-std-b67" => Some("HLG"),
            _ => None,
        }
    }
}

/// A video codec as people know it, from ffprobe's name for it.
pub(super) fn codec_name(codec: &str) -> String {
    match codec {
        "hevc" => "HEVC",
        "h264" => "H.264",
        "av1" => "AV1",
        "vp9" => "VP9",
        "vp8" => "VP8",
        "prores" => "ProRes",
        "mpeg4" => "MPEG-4",
        "mpeg2video" => "MPEG-2",
        other => return other.to_uppercase(),
    }
    .to_string()
}

/// A video's length, picture, codec and tracks, from what ffprobe read of it: `pictures`
/// are its picture streams among `streams`.
pub(super) fn video_block(
    probe: &Value,
    streams: &[Value],
    pictures: &[&Value],
    duration: Option<f64>,
    bitrate: Option<f64>,
) -> Option<Block> {
    let format = &probe["format"];
    let picture = pictures.first()?;
    let transfer = picture["color_transfer"].as_str().unwrap_or_default();
    let hdr = hdr_name(picture, transfer);
    let resolution = match (picture["width"].as_u64(), picture["height"].as_u64()) {
        (Some(width), Some(height)) => Some(format!("{width}×{height}")),
        _ => None,
    };
    let rate = picture["avg_frame_rate"].as_str().and_then(|rate| {
        let (top, bottom) = rate.split_once('/')?;
        let (top, bottom): (f64, f64) = (top.parse().ok()?, bottom.parse().ok()?);
        (bottom > 0.0 && top > 0.0).then(|| {
            let fps = top / bottom;
            if (fps - fps.round()).abs() < 0.005 {
                format!("{fps:.0} fps")
            } else {
                format!("{fps:.2} fps")
            }
        })
    });
    let codec = picture["codec_name"].as_str().map(codec_name);
    let count = |kind: &str, unit: &str| {
        let count = streams
            .iter()
            .filter(|stream| stream["codec_type"] == kind)
            .count();
        (count > 0).then(|| format!("{count} 個{unit}"))
    };
    let chapters = probe["chapters"].as_array().map_or(0, Vec::len);
    let container = format["format_long_name"]
        .as_str()
        .map(|name| name.split(" / ").next().unwrap_or(name).to_string());
    let tracks = [
        container,
        Some(format!("{} 個視訊軌", pictures.len())),
        count("audio", "音訊軌"),
        count("subtitle", "字幕軌"),
        (chapters > 0).then(|| format!("{chapters} 個章節")),
        count("attachment", "附件"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let mut more = Vec::new();
    let primaries = picture["color_primaries"]
        .as_str()
        .map(|primaries| match primaries {
            "bt2020" => "BT.2020".to_string(),
            "bt709" => "BT.709".to_string(),
            "smpte432" => "Display P3".to_string(),
            other => other.to_uppercase(),
        });
    push(&mut more, "色域", primaries);
    push(
        &mut more,
        "轉換函數",
        (!transfer.is_empty()).then(|| transfer.to_uppercase()),
    );
    block(
        "影片",
        INDIGO,
        vec![
            (duration.is_some() || hdr.is_some()).then(|| Part::Hero {
                value: duration.map(duration_text),
                unit: duration.map(|_| "時長".to_string()),
                trailing: hdr.map(String::from),
                small: false,
            }),
            specs(
                [
                    spec(resolution, "解析度", false),
                    spec(rate, "影格率", false),
                    spec(codec, "編碼", false),
                    spec(bitrate.map(bitrate_text), "位元率", false),
                ]
                .into_iter()
                .flatten()
                .collect(),
            ),
            (!tracks.is_empty()).then_some(Part::Caption(tracks)),
            fields(more, 2),
        ],
    )
}
