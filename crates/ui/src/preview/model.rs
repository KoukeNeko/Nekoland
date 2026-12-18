//! 3D models as games and 3D programs keep them, glTF (and its binary GLB), OBJ and STL,
//! drawn by the processor and turned by dragging, pinched or scrolled nearer.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use base64::{engine::general_purpose::STANDARD, Engine};
use gtk::gdk_pixbuf::{InterpType, PixbufLoader};
use gtk::prelude::*;
use gtk::{cairo, glib};
use serde_json::Value;

use super::imaging::Rgba;

/// How wide the view is from top to bottom, in radians.
const FIELD: f32 = 0.6;
/// How far the eye is from the model's middle, in the model's radii, at the first zoom.
const DISTANCE: f32 = 3.4;
/// The zoom stops while the eye is outside the model, so no triangle is behind it.
const ZOOMS: (f32, f32) = (0.25, 2.5);
/// How far the model turns for a pixel dragged, in radians.
const TURN: f32 = 0.01;
/// The light every side has, and where the rest comes from: up, left and in front.
const AMBIENT: f32 = 0.35;
const LIGHT: [f32; 3] = [-0.41, 0.69, 0.6];
/// The longest side a texture is kept at; the view never shows one larger.
const TEXTURE_SIDE: i32 = 1024;
const GREY: [f32; 4] = [0.8, 0.8, 0.8, 1.0];
/// How many rows a processor draws at a time.
const BAND: usize = 32;

pub fn is_model(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| ["glb", "gltf", "obj", "stl"].contains(&extension.to_lowercase().as_str()))
}

#[derive(Clone, Copy)]
struct Corner {
    at: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
}

struct Material {
    color: [f32; 4],
    /// Its place in `Model::textures`.
    texture: Option<usize>,
    /// What is less opaque than this is not drawn: leaves and fences cut out of a texture.
    cutoff: f32,
}

impl Material {
    fn plain(color: [f32; 4]) -> Material {
        Material {
            color,
            texture: None,
            cutoff: 0.0,
        }
    }
}

pub struct Model {
    triangles: Vec<([Corner; 3], usize)>,
    materials: Vec<Material>,
    textures: Vec<Rgba>,
    middle: [f32; 3],
    radius: f32,
}

impl Model {
    fn new(materials: Vec<Material>, textures: Vec<Rgba>) -> Model {
        Model {
            triangles: Vec::new(),
            materials,
            textures,
            middle: [0.0; 3],
            radius: 1.0,
        }
    }

    /// A triangle; its own normal for corners that have none.
    fn push(
        &mut self,
        at: [[f32; 3]; 3],
        normals: [Option<[f32; 3]>; 3],
        uvs: [[f32; 2]; 3],
        material: usize,
    ) {
        let face = normalize(cross(sub(at[1], at[0]), sub(at[2], at[0])));
        let corner = |k: usize| Corner {
            at: at[k],
            normal: normals[k].map_or(face, normalize),
            uv: uvs[k],
        };
        self.triangles.push(([corner(0), corner(1), corner(2)], material));
    }

    /// The model with its middle and size found, or why there is nothing to show.
    fn finished(mut self) -> Result<Model, String> {
        let corners = || {
            self.triangles
                .iter()
                .flat_map(|(corners, _)| corners.iter().map(|corner| corner.at))
        };
        let (mut least, mut most) = ([f32::MAX; 3], [f32::MIN; 3]);
        for at in corners().filter(|at| at.iter().all(|value| value.is_finite())) {
            for axis in 0..3 {
                least[axis] = least[axis].min(at[axis]);
                most[axis] = most[axis].max(at[axis]);
            }
        }
        if least[0] > most[0] {
            return Err("沒有可顯示的面。".into());
        }
        self.middle = [0, 1, 2].map(|axis| (least[axis] + most[axis]) / 2.0);
        self.radius = (length(sub(most, least)) / 2.0).max(f32::EPSILON);
        Ok(self)
    }
}

/// The model in `path`, read by what its extension says it is.
pub fn load(path: &Path) -> Result<Model, String> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let bytes = std::fs::read(path).map_err(|err| err.to_string())?;
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    match extension.as_str() {
        "obj" => Ok(obj(&bytes, folder)),
        "stl" => Ok(stl(&bytes)),
        _ => gltf(&bytes, folder),
    }?
    .finished()
}

// glTF.

fn gltf(bytes: &[u8], folder: &Path) -> Result<Model, String> {
    let (json, bin) = if bytes.starts_with(b"glTF") {
        glb_chunks(bytes).ok_or("GLB 檔案不完整。")?
    } else {
        (
            serde_json::from_slice(bytes).map_err(|err| err.to_string())?,
            None,
        )
    };
    for compressed in ["KHR_draco_mesh_compression", "EXT_meshopt_compression"] {
        if json["extensionsRequired"]
            .as_array()
            .is_some_and(|names| names.iter().any(|name| name == compressed))
        {
            return Err(format!("不支援以 {compressed} 壓縮的模型。"));
        }
    }
    let mut buffers = Vec::new();
    for buffer in json["buffers"].as_array().into_iter().flatten() {
        buffers.push(match buffer["uri"].as_str() {
            Some(uri) => uri_bytes(uri, folder).ok_or_else(|| format!("讀不到「{uri}」。"))?,
            None => bin.clone().unwrap_or_default(),
        });
    }

    let (mut materials, textures) = gltf_materials(&json, &buffers, folder);
    let plain = materials.len();
    materials.push(Material::plain(GREY));

    let mut model = Model::new(materials, textures);
    let nodes = json["nodes"].as_array().map_or(&[][..], Vec::as_slice);
    let scene = &json["scenes"][json["scene"].as_u64().unwrap_or(0) as usize]["nodes"];
    let roots: Vec<usize> = match scene.as_array() {
        Some(roots) => roots
            .iter()
            .filter_map(Value::as_u64)
            .map(|n| n as usize)
            .collect(),
        // Without scenes, every node no other node holds.
        None => {
            let held: Vec<u64> = nodes
                .iter()
                .flat_map(|node| node["children"].as_array().into_iter().flatten())
                .filter_map(Value::as_u64)
                .collect();
            (0..nodes.len())
                .filter(|n| !held.contains(&(*n as u64)))
                .collect()
        }
    };
    let mut stack: Vec<(usize, Mat, u32)> = roots.into_iter().map(|node| (node, IDENTITY, 0)).collect();
    while let Some((index, parent, depth)) = stack.pop() {
        // A file whose nodes hold each other in a ring stops here.
        let Some(node) = nodes.get(index).filter(|_| depth < 64) else {
            continue;
        };
        let matrix = multiply(&parent, &node_matrix(node));
        if let Some(mesh) = node["mesh"].as_u64() {
            add_mesh(
                &mut model,
                &json,
                &buffers,
                &json["meshes"][mesh as usize],
                &matrix,
                plain,
            );
        }
        for child in node["children"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            stack.push((child as usize, matrix, depth + 1));
        }
    }
    Ok(model)
}

/// A glTF's materials, and the textures they are coloured by.
fn gltf_materials(json: &Value, buffers: &[Vec<u8>], folder: &Path) -> (Vec<Material>, Vec<Rgba>) {
    let mut textures = Vec::new();
    let mut decoded: HashMap<u64, Option<usize>> = HashMap::new();
    let mut materials: Vec<Material> = Vec::new();
    for material in json["materials"].as_array().into_iter().flatten() {
        let pbr = &material["pbrMetallicRoughness"];
        let source = pbr["baseColorTexture"]["index"].as_u64().and_then(|index| {
            let texture = &json["textures"][index as usize];
            texture["source"]
                .as_u64()
                .or_else(|| texture["extensions"]["EXT_texture_webp"]["source"].as_u64())
        });
        let texture = source.and_then(|image| {
            *decoded.entry(image).or_insert_with(|| {
                let picture =
                    image_bytes(json, buffers, image as usize, folder).and_then(|bytes| decode(&bytes))?;
                textures.push(picture);
                Some(textures.len() - 1)
            })
        });
        let cutoff = match material["alphaMode"].as_str() {
            Some("MASK") => material["alphaCutoff"].as_f64().unwrap_or(0.5) as f32,
            // shortcut: blended materials are cut at half instead of blended, as they would need sorting.
            Some("BLEND") => 0.5,
            _ => 0.0,
        };
        let color = floats::<4>(&pbr["baseColorFactor"]).unwrap_or([1.0; 4]);
        materials.push(Material {
            color,
            texture,
            cutoff,
        });
    }
    (materials, textures)
}

/// A GLB's JSON and its binary chunk.
fn glb_chunks(bytes: &[u8]) -> Option<(Value, Option<Vec<u8>>)> {
    let (mut at, mut json, mut bin) = (12, None, None);
    while let Some(head) = bytes.get(at..at + 8) {
        let length = u32::from_le_bytes(head[..4].try_into().ok()?) as usize;
        let chunk = bytes.get(at + 8..(at + 8).checked_add(length)?)?;
        match &head[4..] {
            b"JSON" => json = serde_json::from_slice(chunk).ok(),
            b"BIN\0" => bin = Some(chunk.to_vec()),
            _ => {}
        }
        at += 8 + length;
    }
    Some((json?, bin))
}

/// What a glTF URI holds: written in it, or a file beside the model.
fn uri_bytes(uri: &str, folder: &Path) -> Option<Vec<u8>> {
    if let Some(data) = uri.strip_prefix("data:") {
        return STANDARD.decode(data.split_once(";base64,")?.1).ok();
    }
    std::fs::read(folder.join(glib::Uri::unescape_string(uri, None::<&str>)?.as_str())).ok()
}

fn image_bytes(json: &Value, buffers: &[Vec<u8>], image: usize, folder: &Path) -> Option<Vec<u8>> {
    let image = &json["images"][image];
    if let Some(uri) = image["uri"].as_str() {
        return uri_bytes(uri, folder);
    }
    let view = &json["bufferViews"][image["bufferView"].as_u64()? as usize];
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let end = start.checked_add(view["byteLength"].as_u64()? as usize)?;
    buffers
        .get(view["buffer"].as_u64()? as usize)?
        .get(start..end)
        .map(<[u8]>::to_vec)
}

/// A texture, made no larger than the view shows it.
fn decode(bytes: &[u8]) -> Option<Rgba> {
    let loader = PixbufLoader::new();
    let read = loader.write(bytes).and_then(|()| loader.close());
    if let Err(err) = read {
        eprintln!("nekoland-preview: a model's texture: {err}");
        return None;
    }
    let pixbuf = loader.pixbuf()?;
    let side = pixbuf.width().max(pixbuf.height());
    let pixbuf = if side > TEXTURE_SIDE {
        let scale = |length: i32| (length * TEXTURE_SIDE / side).max(1);
        pixbuf.scale_simple(
            scale(pixbuf.width()),
            scale(pixbuf.height()),
            InterpType::Bilinear,
        )?
    } else {
        pixbuf
    };
    Some(Rgba::from_pixbuf(&pixbuf))
}

fn add_mesh(model: &mut Model, json: &Value, buffers: &[Vec<u8>], mesh: &Value, matrix: &Mat, plain: usize) {
    for primitive in mesh["primitives"].as_array().into_iter().flatten() {
        // shortcut: points, lines and strips are not drawn; exporters write triangles.
        if primitive["mode"].as_u64().unwrap_or(4) != 4 {
            continue;
        }
        let attributes = &primitive["attributes"];
        let read = |name: &str| {
            attributes[name]
                .as_u64()
                .and_then(|index| accessor(json, buffers, index as usize))
        };
        let Some(positions) = read("POSITION") else {
            continue;
        };
        let (normals, uvs) = (read("NORMAL"), read("TEXCOORD_0"));
        let count = positions.len() / 3;
        let indices: Vec<usize> = match primitive["indices"].as_u64() {
            Some(index) => match accessor(json, buffers, index as usize) {
                Some(indices) => indices.into_iter().map(|index| index as usize).collect(),
                None => continue,
            },
            None => (0..count).collect(),
        };
        let material = primitive["material"]
            .as_u64()
            .map_or(plain, |m| m as usize)
            .min(plain);
        for triangle in indices.as_chunks::<3>().0 {
            if triangle.iter().any(|&index| index >= count) {
                continue;
            }
            let at = [0, 1, 2].map(|k| point(matrix, three(&positions, triangle[k])));
            let normals = [0, 1, 2].map(|k| {
                normals
                    .as_ref()
                    .filter(|normals| normals.len() >= count * 3)
                    .map(|normals| direction(matrix, three(normals, triangle[k])))
            });
            let uvs = [0, 1, 2].map(|k| match &uvs {
                Some(uvs) if uvs.len() >= count * 2 => {
                    [uvs[triangle[k] * 2] as f32, uvs[triangle[k] * 2 + 1] as f32]
                }
                _ => [0.0; 2],
            });
            model.push(at, normals, uvs, material);
        }
    }
}

fn three(values: &[f64], index: usize) -> [f64; 3] {
    [values[index * 3], values[index * 3 + 1], values[index * 3 + 2]]
}

/// An accessor's values, one after another, whatever kind of number each was kept as.
fn accessor(json: &Value, buffers: &[Vec<u8>], index: usize) -> Option<Vec<f64>> {
    let accessor = &json["accessors"][index];
    let count = accessor["count"].as_u64()? as usize;
    let width = match accessor["type"].as_str()? {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        _ => return None,
    };
    let kind = accessor["componentType"].as_u64()?;
    let size = match kind {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        _ => return None,
    };
    let normalized = accessor["normalized"].as_bool().unwrap_or(false);
    let view = &json["bufferViews"][accessor["bufferView"].as_u64()? as usize];
    let buffer = buffers.get(view["buffer"].as_u64()? as usize)?;
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
    let stride = view["byteStride"]
        .as_u64()
        .map_or(size * width, |stride| stride as usize);
    // Every value inside the buffer before any is read, so a count no file holds takes no memory.
    let end = count
        .checked_sub(1)?
        .checked_mul(stride)?
        .checked_add(start + size * width)?;
    if end > buffer.len() {
        return None;
    }
    let mut values = Vec::with_capacity(count * width);
    for item in 0..count {
        for component in 0..width {
            let at = start + item * stride + component * size;
            let b = &buffer[at..at + size];
            values.push(match (kind, normalized) {
                (5126, _) => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                (5125, _) => f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                (5123, false) => f64::from(u16::from_le_bytes([b[0], b[1]])),
                (5123, true) => f64::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0,
                (5122, false) => f64::from(i16::from_le_bytes([b[0], b[1]])),
                (5122, true) => (f64::from(i16::from_le_bytes([b[0], b[1]])) / 32767.0).max(-1.0),
                (5121, false) => f64::from(b[0]),
                (5121, true) => f64::from(b[0]) / 255.0,
                (_, false) => f64::from(b[0] as i8),
                (_, true) => (f64::from(b[0] as i8) / 127.0).max(-1.0),
            });
        }
    }
    Some(values)
}

fn floats<const N: usize>(value: &Value) -> Option<[f32; N]> {
    let values = value.as_array().filter(|values| values.len() == N)?;
    let mut out = [0.0; N];
    for (out, value) in out.iter_mut().zip(values) {
        *out = value.as_f64()? as f32;
    }
    Some(out)
}

/// Four by four, column after column.
type Mat = [f64; 16];
const IDENTITY: Mat = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

fn multiply(a: &Mat, b: &Mat) -> Mat {
    let mut out = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            out[column * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum();
        }
    }
    out
}

/// Where a node puts what it holds: its matrix, or its move, turn and size.
fn node_matrix(node: &Value) -> Mat {
    if let Some(matrix) = node["matrix"].as_array().filter(|m| m.len() == 16) {
        let mut out = IDENTITY;
        for (out, value) in out.iter_mut().zip(matrix) {
            *out = value.as_f64().unwrap_or(0.0);
        }
        return out;
    }
    let floats = |key: &str, or: &[f64]| -> Vec<f64> {
        node[key].as_array().filter(|v| v.len() == or.len()).map_or_else(
            || or.to_vec(),
            |v| v.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect(),
        )
    };
    let (t, s) = (floats("translation", &[0.0; 3]), floats("scale", &[1.0; 3]));
    let [x, y, z, w] =
        <[f64; 4]>::try_from(floats("rotation", &[0.0, 0.0, 0.0, 1.0])).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
        ],
        [
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
        ],
        [
            2.0 * (x * z + y * w),
            2.0 * (y * z - x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    [
        r[0][0] * s[0],
        r[0][1] * s[0],
        r[0][2] * s[0],
        0.0,
        r[1][0] * s[1],
        r[1][1] * s[1],
        r[1][2] * s[1],
        0.0,
        r[2][0] * s[2],
        r[2][1] * s[2],
        r[2][2] * s[2],
        0.0,
        t[0],
        t[1],
        t[2],
        1.0,
    ]
}

fn point(m: &Mat, p: [f64; 3]) -> [f32; 3] {
    [0, 1, 2].map(|row| (m[row] * p[0] + m[4 + row] * p[1] + m[8 + row] * p[2] + m[12 + row]) as f32)
}

// shortcut: a normal is turned as a direction, which is only right while a node scales every
// axis alike; the inverse transpose would be needed for the rest.
fn direction(m: &Mat, d: [f64; 3]) -> [f32; 3] {
    [0, 1, 2].map(|row| (m[row] * d[0] + m[4 + row] * d[1] + m[8 + row] * d[2]) as f32)
}

// OBJ, with the colours and textures of its MTL.

fn obj(bytes: &[u8], folder: &Path) -> Model {
    let text = String::from_utf8_lossy(bytes);
    let (mut at, mut uv, mut normal): (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[f32; 3]>) = Default::default();
    let mut model = Model::new(vec![Material::plain(GREY)], Vec::new());
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut material = 0;
    for line in text.lines() {
        let line = line.trim();
        let (key, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(key, rest)| (key, rest.trim()));
        // What a line leaves out is 0.
        let numbers = || {
            rest.split_whitespace()
                .map(|word| word.parse::<f32>().unwrap_or(0.0))
                .chain(std::iter::repeat(0.0))
        };
        match key {
            "v" => at.push(take(numbers()).unwrap_or_default()),
            "vn" => normal.push(take(numbers()).unwrap_or_default()),
            // OBJ counts a texture's rows from the bottom.
            "vt" => {
                let [u, v] = take(numbers()).unwrap_or_default();
                uv.push([u, 1.0 - v]);
            }
            "mtllib" => mtl(&mut model, &mut names, &folder.join(rest)),
            "usemtl" => material = names.get(rest).copied().unwrap_or(0),
            "f" => {
                let corners: Vec<[Option<usize>; 3]> = rest
                    .split_whitespace()
                    .map(|word| {
                        let mut parts = word.split('/');
                        [at.len(), uv.len(), normal.len()].map(|count| obj_index(parts.next(), count))
                    })
                    .collect();
                // A face of more corners is a fan of triangles.
                for k in 1..corners.len().saturating_sub(1) {
                    let three = [corners[0], corners[k], corners[k + 1]];
                    let Some(positions) = three
                        .iter()
                        .map(|c| c[0].map(|i| at[i]))
                        .collect::<Option<Vec<_>>>()
                    else {
                        continue;
                    };
                    model.push(
                        [positions[0], positions[1], positions[2]],
                        three.map(|c| c[2].map(|i| normal[i])),
                        three.map(|c| c[1].map_or([0.0; 2], |i| uv[i])),
                        material,
                    );
                }
            }
            _ => {}
        }
    }
    model
}

fn take<const N: usize>(mut numbers: impl Iterator<Item = f32>) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    for out in &mut out {
        *out = numbers.next()?;
    }
    Some(out)
}

/// An OBJ index, counted from 1, or back from the last when below 0.
fn obj_index(word: Option<&str>, count: usize) -> Option<usize> {
    let index: i64 = word?.parse().ok()?;
    let index = if index < 0 {
        count as i64 + index
    } else {
        index - 1
    };
    (0..count as i64).contains(&index).then_some(index as usize)
}

/// The materials an MTL names; a model whose MTL is missing is drawn grey.
fn mtl(model: &mut Model, names: &mut HashMap<String, usize>, path: &Path) {
    let Ok(bytes) = std::fs::read(path) else { return };
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    let mut current = None;
    for line in String::from_utf8_lossy(&bytes).lines() {
        let line = line.trim();
        let (key, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(key, rest)| (key, rest.trim()));
        match (key, current) {
            ("newmtl", _) => {
                names.insert(rest.to_owned(), model.materials.len());
                current = Some(model.materials.len());
                model.materials.push(Material::plain([1.0; 4]));
            }
            ("Kd", Some(index)) => {
                if let Some([r, g, b]) = take(rest.split_whitespace().filter_map(|word| word.parse().ok())) {
                    model.materials[index].color = [r, g, b, 1.0];
                }
            }
            ("map_Kd", Some(index)) => {
                // The file is the last word, after any options; Windows' exporters write backslashes.
                let name = rest
                    .split_whitespace()
                    .last()
                    .unwrap_or_default()
                    .replace('\\', "/");
                if let Some(texture) = std::fs::read(folder.join(name))
                    .ok()
                    .and_then(|bytes| decode(&bytes))
                {
                    model.textures.push(texture);
                    model.materials[index].texture = Some(model.textures.len() - 1);
                }
            }
            _ => {}
        }
    }
}

// STL, binary or text, as 3D printing keeps it: Z up, turned here to Y up as the others.

fn stl(bytes: &[u8]) -> Model {
    let count = bytes
        .get(80..84)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let corners: Vec<[f32; 3]> =
        if count.is_some_and(|count| Some(bytes.len()) == count.checked_mul(50).map(|n| n + 84)) {
            bytes[84..]
                .as_chunks::<50>()
                .0
                .iter()
                .flat_map(|facet| {
                    (0..3).map(move |k| {
                        [0, 1, 2].map(|c| {
                            let at = 12 + k * 12 + c * 4;
                            f32::from_le_bytes([facet[at], facet[at + 1], facet[at + 2], facet[at + 3]])
                        })
                    })
                })
                .collect()
        } else {
            String::from_utf8_lossy(bytes)
                .lines()
                .filter_map(|line| line.trim().strip_prefix("vertex"))
                .filter_map(|rest| take(rest.split_whitespace().filter_map(|word| word.parse().ok())))
                .collect()
        };
    let mut model = Model::new(vec![Material::plain(GREY)], Vec::new());
    for triangle in corners.as_chunks::<3>().0 {
        let at = [0, 1, 2].map(|k| [triangle[k][0], triangle[k][2], -triangle[k][1]]);
        model.push(at, [None; 3], [[0.0; 2]; 3], 0);
    }
    model
}

// Drawing.

/// Which way the model is turned and how near it is.
#[derive(Clone, Copy)]
pub struct View {
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl Default for View {
    /// A little from the side and above, as a model is first seen in a game's store.
    fn default() -> View {
        View {
            yaw: 0.5,
            pitch: 0.35,
            zoom: 1.0,
        }
    }
}

/// A triangle as it is on the screen this time.
struct Projected {
    /// Its place in `Model::triangles`.
    index: usize,
    /// Each corner's nearness, one over its distance from the eye.
    near: [f32; 3],
    normals: [[f32; 3]; 3],
    /// Each corner's weight at a pixel (x, y) is a x + b y + c, by these [a, b, c].
    weights: [[f32; 3]; 3],
    /// The pixels around it, the last of each range left out.
    columns: (usize, usize),
    rows: (usize, usize),
}

/// The model drawn `width` by `height`, clear where it is not: a band of rows to each
/// processor, as a large window has millions of pixels to fill every time it turns.
pub fn render(model: &Model, view: View, width: usize, height: usize) -> Rgba {
    let mut picture = Rgba {
        width,
        height,
        bytes: vec![0; width * height * 4],
    };
    if width == 0 || height == 0 {
        return picture;
    }
    let ((yaw_sin, yaw_cos), (pitch_sin, pitch_cos)) = (view.yaw.sin_cos(), view.pitch.sin_cos());
    let turn = |v: [f32; 3]| {
        let (x, z) = (v[0] * yaw_cos + v[2] * yaw_sin, -v[0] * yaw_sin + v[2] * yaw_cos);
        [
            x,
            v[1] * pitch_cos - z * pitch_sin,
            v[1] * pitch_sin + z * pitch_cos,
        ]
    };
    let distance = DISTANCE / view.zoom.clamp(ZOOMS.0, ZOOMS.1);
    let focal = width.min(height) as f32 / 2.0 / (FIELD / 2.0).tan();
    let (middle_x, middle_y) = (width as f32 / 2.0, height as f32 / 2.0);
    let mut projected: Vec<Projected> = model
        .triangles
        .iter()
        .enumerate()
        .filter_map(|(index, (corners, _))| {
            let screen = corners.map(|corner| {
                let p = turn(sub(corner.at, model.middle).map(|v| v / model.radius));
                let near = 1.0 / (distance - p[2]);
                [
                    middle_x + p[0] * focal * near,
                    middle_y - p[1] * focal * near,
                    near,
                ]
            });
            let [a, b, c] = screen;
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if !area.is_finite() || area.abs() < 1e-9 {
                return None;
            }
            // The weight of the corner across from the edge `from`→`to`.
            let edge = |from: [f32; 3], to: [f32; 3]| {
                let (x, y) = (-(to[1] - from[1]) / area, (to[0] - from[0]) / area);
                [x, y, -(x * from[0] + y * from[1])]
            };
            let bound = |axis: usize, most: usize| {
                let (least, greatest) = screen
                    .iter()
                    .fold((f32::MAX, f32::MIN), |(l, g), s| (l.min(s[axis]), g.max(s[axis])));
                (
                    least.floor().max(0.0) as usize,
                    (greatest.ceil().max(0.0) as usize).min(most),
                )
            };
            let (columns, rows) = (bound(0, width), bound(1, height));
            (columns.0 < columns.1 && rows.0 < rows.1).then(|| Projected {
                index,
                near: screen.map(|s| s[2]),
                normals: corners.map(|corner| turn(corner.normal)),
                weights: [edge(b, c), edge(c, a), edge(a, b)],
                columns,
                rows,
            })
        })
        .collect();
    // Nearest first, so what is behind fails the depth test before it is shaded.
    projected.sort_unstable_by(|a, b| b.near.iter().sum::<f32>().total_cmp(&a.near.iter().sum::<f32>()));
    // Narrow bands, each taken by the next processor free, as the model fills some rows and
    // not others.
    let bands = std::sync::Mutex::new(picture.bytes.chunks_mut(BAND * width * 4).enumerate());
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let next = bands
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .next();
                let Some((band, bytes)) = next else { break };
                draw_band(model, &projected, bytes, band * BAND, width);
            });
        }
    });
    picture
}

/// The rows from `first` on that `bytes` holds.
fn draw_band(model: &Model, projected: &[Projected], bytes: &mut [u8], first: usize, width: usize) {
    let last = first + bytes.len() / 4 / width;
    // How near each pixel drawn is; 0 is nothing yet.
    let mut nearness = vec![0.0f32; bytes.len() / 4];
    for triangle in projected {
        let (top, bottom) = (triangle.rows.0.max(first), triangle.rows.1.min(last));
        let (corners, material) = &model.triangles[triangle.index];
        let material = &model.materials[*material];
        let texture = material.texture.map(|index| &model.textures[index]);
        for y in top..bottom {
            let py = y as f32 + 0.5;
            // The row's pixels inside all three edges, so a long thin triangle's box is not
            // searched pixel by pixel.
            let (mut from, mut to) = (triangle.columns.0 as f32, triangle.columns.1 as f32 - 1.0);
            for [a, b, c] in triangle.weights {
                let rest = b * py + c;
                let crossing = -rest / a - 0.5;
                if a > 0.0 {
                    from = from.max(crossing.ceil());
                } else if a < 0.0 {
                    to = to.min(crossing.floor());
                } else if rest < 0.0 {
                    to = -1.0;
                }
            }
            if from > to {
                continue;
            }
            for x in from as usize..=to as usize {
                let px = x as f32 + 0.5;
                let weights = triangle.weights.map(|[a, b, c]| a * px + b * py + c);
                if weights.iter().any(|&w| w < 0.0) {
                    continue;
                }
                let near: f32 = (0..3).map(|k| weights[k] * triangle.near[k]).sum();
                let at = (y - first) * width + x;
                if near <= nearness[at] {
                    continue;
                }
                // Each corner's share, as it is in the model rather than on the screen.
                let share = [0, 1, 2].map(|k| weights[k] * triangle.near[k] / near);
                let mut color = material.color;
                if let Some(texture) = texture {
                    let uv = [0, 1].map(|axis| (0..3).map(|k| share[k] * corners[k].uv[axis]).sum::<f32>());
                    let texel = texture.pixel(
                        texel_index(uv[0], texture.width),
                        texel_index(uv[1], texture.height),
                    );
                    for channel in 0..4 {
                        color[channel] *= f32::from(texel[channel]) / 255.0;
                    }
                }
                if color[3] < material.cutoff {
                    continue;
                }
                let mut normal = normalize(
                    [0, 1, 2].map(|axis| (0..3).map(|k| share[k] * triangle.normals[k][axis]).sum::<f32>()),
                );
                // Both sides of a face are lit, as games draw thin parts.
                if normal[2] < 0.0 {
                    normal = normal.map(|v| -v);
                }
                let light = AMBIENT + (1.0 - AMBIENT) * dot(normal, LIGHT).max(0.0);
                nearness[at] = near;
                let rgb = [0, 1, 2].map(|channel| (color[channel] * light * 255.0).clamp(0.0, 255.0) as u8);
                bytes[at * 4..at * 4 + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
    }
}

/// A texture's row or column at `coordinate`, the texture repeating past its edges.
fn texel_index(coordinate: f32, length: usize) -> usize {
    ((coordinate.rem_euclid(1.0) * length as f32) as usize).min(length - 1)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn normalize(a: [f32; 3]) -> [f32; 3] {
    let length = length(a);
    if length > 0.0 {
        a.map(|v| v / length)
    } else {
        [0.0, 0.0, 1.0]
    }
}

// The view in the window.

/// The model shown, drawn again as it is dragged around, pinched or scrolled.
#[derive(Clone)]
pub struct Viewer {
    pub area: gtk::DrawingArea,
    model: Rc<RefCell<Option<Model>>>,
    view: Rc<Cell<View>>,
}

impl Default for Viewer {
    fn default() -> Viewer {
        Viewer::new()
    }
}

impl Viewer {
    pub fn new() -> Viewer {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .css_classes(["pv-canvas"])
            .build();
        area.set_cursor_from_name(Some("grab"));
        let model: Rc<RefCell<Option<Model>>> = Rc::default();
        let view = Rc::new(Cell::new(View::default()));

        let (shown, at) = (model.clone(), view.clone());
        area.set_draw_func(move |area, cr, width, height| {
            let Some(model) = &*shown.borrow() else { return };
            let density = area.scale_factor();
            let picture = render(
                model,
                at.get(),
                (width * density).max(0) as usize,
                (height * density).max(0) as usize,
            );
            let Some(surface) = surface_of(&picture) else {
                return;
            };
            surface.set_device_scale(f64::from(density), f64::from(density));
            if let Err(err) = cr
                .set_source_surface(&surface, 0.0, 0.0)
                .and_then(|()| cr.paint())
            {
                eprintln!("nekoland-preview: drawing a model: {err}");
            }
        });

        // Where a drag or pinch started from.
        let from = Rc::new(Cell::new(View::default()));
        let drag = gtk::GestureDrag::new();
        let (start, at) = (from.clone(), view.clone());
        drag.connect_drag_begin(move |_, _, _| start.set(at.get()));
        let (start, at) = (from.clone(), view.clone());
        drag.connect_drag_update(move |drag, dx, dy| {
            let start = start.get();
            at.set(View {
                yaw: start.yaw + dx as f32 * TURN,
                pitch: (start.pitch + dy as f32 * TURN).clamp(-1.5, 1.5),
                ..start
            });
            redraw(drag);
        });
        area.add_controller(drag);

        let pinch = gtk::GestureZoom::new();
        let (start, at) = (from.clone(), view.clone());
        pinch.connect_begin(move |_, _| start.set(at.get()));
        let at = view.clone();
        pinch.connect_scale_changed(move |pinch, scale| {
            let start = from.get();
            at.set(View {
                zoom: (start.zoom * scale as f32).clamp(ZOOMS.0, ZOOMS.1),
                ..at.get()
            });
            redraw(pinch);
        });
        area.add_controller(pinch);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let at = view.clone();
        scroll.connect_scroll(move |scroll, _, dy| {
            let now = at.get();
            at.set(View {
                zoom: (now.zoom * 1.1f32.powf(-dy as f32)).clamp(ZOOMS.0, ZOOMS.1),
                ..now
            });
            redraw(scroll);
            glib::Propagation::Stop
        });
        area.add_controller(scroll);

        Viewer { area, model, view }
    }

    /// Shows `model` as it is first seen, or lets the one shown go.
    pub fn set(&self, model: Option<Model>) {
        *self.model.borrow_mut() = model;
        self.view.set(View::default());
        self.area.queue_draw();
    }
}

fn redraw(controller: &impl IsA<gtk::EventController>) {
    if let Some(widget) = controller.widget() {
        widget.queue_draw();
    }
}

fn surface_of(picture: &Rgba) -> Option<cairo::ImageSurface> {
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, picture.width as i32, picture.height as i32)
            .ok()?;
    let stride = surface.stride() as usize;
    {
        let mut data = surface.data().ok()?;
        for (row, source) in data
            .chunks_mut(stride)
            .zip(picture.bytes.chunks(picture.width * 4))
        {
            // Every pixel is wholly clear or wholly opaque, so nothing needs premultiplying.
            for (pixel, &[r, g, b, a]) in row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(source.as_chunks::<4>().0)
            {
                *pixel = u32::from_be_bytes([a, r, g, b]).to_ne_bytes();
            }
        }
    }
    Some(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One triangle, red, facing the eye.
    fn triangle_glb() -> Vec<u8> {
        let positions: Vec<u8> = [-1.0f32, -1.0, 0.0, 1.0, -1.0, 0.0, 0.0, 1.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "mesh": 0, "translation": [5.0, 0.0, 0.0] }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 }, "material": 0 }] }],
            "materials": [{ "pbrMetallicRoughness": { "baseColorFactor": [1.0, 0.0, 0.0, 1.0] } }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" }],
            "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
            "buffers": [{ "byteLength": 36 }],
        });
        let mut json = serde_json::to_vec(&json).unwrap();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut glb = b"glTF".to_vec();
        glb.extend(2u32.to_le_bytes());
        glb.extend((12 + 8 + json.len() as u32 + 8 + 36).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        glb.extend(36u32.to_le_bytes());
        glb.extend(b"BIN\0");
        glb.extend(positions);
        glb
    }

    #[test]
    fn a_glb_is_drawn_in_the_middle_in_its_colour() {
        let model = gltf(&triangle_glb(), Path::new("."))
            .and_then(Model::finished)
            .unwrap();
        assert_eq!(model.middle, [5.0, 0.0, 0.0]);
        let picture = render(
            &model,
            View {
                yaw: 0.0,
                pitch: 0.0,
                zoom: 1.0,
            },
            64,
            64,
        );
        let [r, g, b, a] = picture.pixel(32, 32);
        assert!(r > 100 && g == 0 && b == 0 && a == 255);
        assert_eq!(picture.pixel(1, 1)[3], 0);
    }

    #[test]
    fn an_obj_face_of_four_corners_is_two_triangles() {
        let text = b"v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nf 1/1 2/1 3/1 -1/1\nf 1 2 9\n";
        let model = obj(text, Path::new("."));
        assert_eq!(model.triangles.len(), 2);
        // Its texture's row counted from the top.
        assert_eq!(model.triangles[0].0[0].uv, [0.0, 1.0]);
    }

    #[test]
    fn a_count_no_buffer_holds_reads_nothing() {
        let json = serde_json::json!({
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 4_000_000_000u64, "type": "VEC3" }],
            "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
        });
        assert!(accessor(&json, &[vec![0; 36]], 0).is_none());
    }
}
