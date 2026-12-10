//! How the panel is drawn: what the settings hide is left out, and the pen sets the header,
//! the kind's block, the fields, the place and the note one under another.

use super::*;

/// The panel for `facts` as `look` says, and where its values and note are in it.
pub(super) fn draw_panel(
    facts: &Facts,
    icon: Option<&ImageSurface>,
    look: &Look,
) -> Option<(Picture, Vec<(Rectangle<f64, Logical>, Spot)>)> {
    let (surface, spots) = paint_panel(facts, icon, look)?;
    Some((text::picture(surface)?, spots))
}

/// `facts` without what `hidden` leaves out: a kind's block by its name, one of its fields by
/// `name/label`, a date or file detail by `dates/label` or `file/label`.
pub(super) fn without_hidden(facts: &Facts, hidden: &[String]) -> Facts {
    let hides = |group: &str, label: &str| {
        let label = fileinfo::plain_label(label);
        hidden
            .iter()
            .any(|name| name.strip_prefix(group).and_then(|rest| rest.strip_prefix('/')) == Some(label))
    };
    let fields = |group: &str, fields: &[Field]| -> Vec<Field> {
        fields
            .iter()
            .filter(|field| !hides(group, &field.label))
            .cloned()
            .collect()
    };
    let block = |block: &Option<Block>| -> Option<Block> {
        let block = block
            .as_ref()
            .filter(|block| !hidden.contains(&block.name))?;
        let parts: Vec<Part> = block
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Fields(list, columns) => {
                    let list = fields(&block.name, list);
                    (!list.is_empty()).then_some(Part::Fields(list, *columns))
                }
                Part::Specs(specs) => {
                    let specs: Vec<Spec> = specs
                        .iter()
                        .filter(|spec| !hides(&block.name, &spec.label))
                        .cloned()
                        .collect();
                    (!specs.is_empty()).then_some(Part::Specs(specs))
                }
                other => Some(other.clone()),
            })
            .collect();
        (!parts.is_empty()).then(|| Block {
            parts,
            ..block.clone()
        })
    };
    Facts {
        block: block(&facts.block),
        source: block(&facts.source),
        dates: fields("dates", &facts.dates),
        file: fields("file", &facts.file),
        ..facts.clone()
    }
}

/// The panel drawn into a surface, at `text::picture_scale` pixels to the point.
pub(super) fn paint_panel(
    facts: &Facts,
    icon: Option<&ImageSurface>,
    look: &Look,
) -> Option<(ImageSurface, Vec<(Rectangle<f64, Logical>, Spot)>)> {
    let facts = &without_hidden(facts, &look.hidden);
    // Laid out once to learn how tall it is, then drawn.
    let probe = Context::new(ImageSurface::create(Format::ARgb32, 1, 1).ok()?).ok()?;
    let (width, height) = Pen::new(&probe, look, icon).panel(facts);
    let surface = text::canvas(width, height).ok()?;
    let cr = Context::new(&surface).ok()?;
    let (r, g, b, tint) = crate::glass::tint(look.dark, Tier::Menu);
    // Without glass behind it, the panel is its colour at the opacity chosen.
    let a = if look.glass { tint } else { look.opacity };
    text::rounded_rectangle(
        &cr,
        0.0,
        0.0,
        f64::from(width),
        f64::from(height),
        f64::from(RADIUS),
    );
    cr.set_source_rgba(r, g, b, a);
    let _ = cr.fill();
    let mut pen = Pen::new(&cr, look, icon);
    pen.panel(facts);
    let spots = std::mem::take(&mut pen.spots);
    drop(pen);
    drop(cr);
    Some((surface, spots))
}

/// Draws the panel from the top down, noting where each value to copy is.
pub(super) struct Pen<'a> {
    pub(super) cr: &'a Context,
    pub(super) look: &'a Look,
    pub(super) icon: Option<&'a ImageSurface>,
    pub(super) colors: menubar::Colors,
    pub(super) width: f64,
    pub(super) pad: f64,
    pub(super) gap: f64,
    pub(super) icon_side: f64,
    pub(super) y: f64,
    pub(super) spots: Vec<(Rectangle<f64, Logical>, Spot)>,
    /// How many values to copy have been drawn, to know the one the pointer is on.
    pub(super) copyable: usize,
}

impl<'a> Pen<'a> {
    pub(super) fn new(cr: &'a Context, look: &'a Look, icon: Option<&'a ImageSurface>) -> Self {
        let pad = if look.compact { COMPACT_PADDING } else { PADDING };
        Self {
            cr,
            look,
            icon,
            colors: menubar::colors(look.dark),
            width: f64::from(look.width),
            pad,
            gap: if look.compact { COMPACT_GAP } else { GAP },
            icon_side: if look.compact {
                COMPACT_ICON
            } else {
                f64::from(ICON)
            },
            y: pad,
            spots: Vec::new(),
            copyable: 0,
        }
    }

    pub(super) fn inner(&self) -> f64 {
        self.width - self.pad * 2.0
    }

    pub(super) fn shows(&self, section: &str) -> bool {
        !self.look.hidden.iter().any(|hidden| hidden == section)
    }

    pub(super) fn layout(&self, font: &str, text: &str, width: f64) -> pango::Layout {
        let layout = text::new_layout(self.cr);
        let mut font = text::font(font);
        font.set_size((f64::from(font.size()) * self.look.font_scale).round() as i32);
        layout.set_font_description(Some(&font));
        layout.set_text(text);
        layout.set_width((width * f64::from(pango::SCALE)) as i32);
        layout.set_wrap(pango::WrapMode::WordChar);
        layout
    }

    pub(super) fn ink(&self, (r, g, b): Rgb) {
        self.cr.set_source_rgb(r, g, b);
    }

    /// Text at `x` and `y`, `width` wide, returning its height; a value to copy when
    /// `copy` is given.
    pub(super) fn text(&mut self, layout: &pango::Layout, x: f64, y: f64, color: Rgb, copy: Option<&str>) -> f64 {
        let (ink, logical) = layout.pixel_extents();
        let height = f64::from(logical.height());
        if let Some(value) = copy {
            let left = x + f64::from(ink.x().min(logical.x()));
            let width = f64::from(ink.width().max(1));
            self.spot(
                Rectangle::new((left - 3.0, y - 1.0).into(), (width + 6.0, height + 2.0).into()),
                value,
            );
        }
        self.ink(color);
        self.cr.move_to(x, y);
        pangocairo::functions::show_layout(self.cr, layout);
        height
    }

    /// A value to copy at `rect`: with Alt held, the one under the pointer is marked, and
    /// one copied has a check after it.
    pub(super) fn spot(&mut self, rect: Rectangle<f64, Logical>, value: &str) {
        let hot = self.look.locked && self.look.hot == Some(self.copyable);
        self.copyable += 1;
        if hot {
            let (r, g, b) = self.colors.ink;
            self.cr.set_source_rgba(r, g, b, 0.10);
            text::rounded_rectangle(self.cr, rect.loc.x, rect.loc.y, rect.size.w, rect.size.h, f64::from(crate::radius::INNER));
            let _ = self.cr.fill();
        }
        let copied = self.look.copied.as_deref() == Some(value);
        let mark = match (copied, hot) {
            (true, _) => text::named_icon("object-select-symbolic", "", 12, GREEN),
            (false, true) => text::named_icon("edit-copy-symbolic", "", 12, self.colors.ink_3),
            _ => None,
        };
        if let Some(mark) = mark {
            let x = (rect.loc.x + rect.size.w + 2.0).min(self.width - self.pad - 12.0);
            let _ = self.cr.save();
            self.cr.translate(x, rect.loc.y + (rect.size.h - 12.0) / 2.0);
            stacks::paint_fitted(self.cr, &mark, 12.0, 1.0);
            let _ = self.cr.restore();
        }
        self.spots.push((rect, Spot::Copy(value.to_string())));
    }

    pub(super) fn rule(&mut self) {
        self.y += self.gap;
        let (r, g, b) = self.colors.ink;
        self.cr.set_source_rgba(r, g, b, 0.12);
        self.cr.rectangle(self.pad, self.y, self.inner(), 1.0);
        let _ = self.cr.fill();
        self.y += 1.0 + self.gap;
    }

    /// Lays out and draws the whole panel, returning its size.
    pub(super) fn panel(&mut self, facts: &Facts) -> (i32, i32) {
        if self.look.style == HoverStyle::Tooltip {
            return self.tooltip(facts);
        }
        self.header(facts);
        if self.shows("type") {
            if let Some(block) = &facts.block {
                self.rule();
                self.block(block);
            }
        }
        // A picture's frame goes beside the dates, or at the end of its block without them.
        let frame = facts.frame.filter(|_| self.shows("type"));
        let dates = self.shows("dates") && !facts.dates.is_empty();
        if let (Some(frame), false) = (frame, dates) {
            self.y += self.gap;
            let y = self.y;
            self.y += self.frame(frame, self.pad, y);
        }
        if self.shows("source") {
            if let Some(source) = &facts.source {
                self.rule();
                self.block(source);
            }
        }
        if dates {
            self.rule();
            match frame {
                Some(frame) => {
                    let y = self.y;
                    let drawn = self.frame(frame, self.pad, y);
                    let x = self.pad + 150.0;
                    let width = self.width - self.pad - x;
                    let mut bottom = y;
                    for field in &facts.dates {
                        bottom += self.field(field, x, bottom, width) + 8.0;
                    }
                    self.y = (y + drawn).max(bottom - 8.0);
                }
                None => self.fields(&facts.dates, 2),
            }
        }
        if self.shows("file") && !facts.file.is_empty() {
            self.rule();
            self.fields(&facts.file, 2);
        }
        if self.shows("location") {
            self.rule();
            self.location(facts);
        }
        if self.shows("notes") {
            self.rule();
            self.note();
        }
        (self.width as i32, (self.y + self.pad).ceil() as i32)
    }

    /// As Windows' tooltip says it: the name, then the kind, size and date, a line each.
    pub(super) fn tooltip(&mut self, facts: &Facts) -> (i32, i32) {
        const PAD: f64 = 8.0;
        let lines: Vec<String> = [
            Some(format!("類型：{}", facts.kind)),
            facts.size.as_ref().map(|size| format!("大小：{size}")),
            facts.modified.as_ref().map(|date| format!("修改日期：{date}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        let name = self.layout("Semibold 11", &facts.name, self.width - PAD * 2.0);
        let body = self.layout("10.5", &lines.join("\n"), self.width - PAD * 2.0);
        let width = name.pixel_size().0.max(body.pixel_size().0);
        let mut y = PAD;
        y += self.text(&name, PAD, y, self.colors.ink, None) + 2.0;
        y += self.text(&body, PAD, y, self.colors.ink_3, None);
        (width + PAD as i32 * 2, (y + PAD).ceil() as i32)
    }

    pub(super) fn header(&mut self, facts: &Facts) {
        let icon = self.icon.filter(|_| self.shows("icon"));
        let icon_side = if icon.is_some() { self.icon_side } else { 0.0 };
        let x = if icon.is_some() {
            self.pad + icon_side + 10.0
        } else {
            self.pad
        };
        let width = self.width - self.pad - x;
        if let Some(icon) = icon {
            let _ = self.cr.save();
            self.cr.translate(self.pad, self.y);
            stacks::paint_fitted(self.cr, icon, self.icon_side, 1.0);
            let _ = self.cr.restore();
        }
        let top = self.y;
        let mut y = top;
        let name = self.layout("Semibold 12.5", &facts.name, width);
        y += self.text(&name, x, y, self.colors.ink, Some(&facts.name)) + 2.0;
        let details = self.layout("10.5", &facts.details, width);
        y += self.text(&details, x, y, self.colors.ink_3, Some(&facts.details));
        if self.shows("tags") && !facts.tags.is_empty() {
            y += 3.0;
            let mut tag_x = x;
            for tag in &facts.tags {
                let layout = self.layout("10", tag, width);
                let (tag_width, tag_height) = layout.pixel_size();
                if tag_x + 11.0 + f64::from(tag_width) > self.width - self.pad && tag_x > x {
                    tag_x = x;
                    y += f64::from(tag_height) + 2.0;
                }
                let (r, g, b) = self.colors.ink_3;
                self.cr.set_source_rgb(r, g, b);
                self.cr.arc(
                    tag_x + 3.5,
                    y + f64::from(tag_height) / 2.0,
                    3.5,
                    0.0,
                    std::f64::consts::TAU,
                );
                let _ = self.cr.fill();
                self.text(&layout, tag_x + 11.0, y, self.colors.ink_3, None);
                tag_x += 11.0 + f64::from(tag_width) + 10.0;
            }
            y += self.layout("10", "標", width).pixel_size().1 as f64;
        }
        self.y = y.max(top + icon_side);
    }

    pub(super) fn block(&mut self, block: &Block) {
        let mut first = true;
        for part in &block.parts {
            if !first {
                self.y += 8.0;
            }
            first = false;
            match part {
                Part::Title {
                    title,
                    points,
                    accent,
                    subtitle,
                } => {
                    let inner = self.inner();
                    let lines = [
                        title
                            .as_ref()
                            .map(|title| (format!("Semibold {points}"), title, self.colors.ink)),
                        accent
                            .as_ref()
                            .map(|accent| ("12".to_string(), accent, block.color)),
                        subtitle
                            .as_ref()
                            .map(|subtitle| ("11".to_string(), subtitle, self.colors.ink_3)),
                    ];
                    for (font, line, color) in lines.into_iter().flatten() {
                        let layout = self.layout(&font, line, inner);
                        self.y += self.text(&layout, self.pad, self.y, color, Some(line)) + 1.0;
                    }
                }
                Part::Hero {
                    value,
                    unit,
                    trailing,
                    small,
                } => self.hero(
                    value.as_deref(),
                    unit.as_deref(),
                    trailing.as_deref(),
                    *small,
                    block.color,
                ),
                Part::Specs(specs) => self.specs(specs, block.color),
                Part::Caption(caption) => {
                    let layout = self.layout("10.5", caption, self.inner());
                    self.y += self.text(&layout, self.pad, self.y, self.colors.ink_3, Some(caption));
                }
                Part::Sample(png) => {
                    // Drawn in the panel's ink through the sample's coverage, narrowed to fit.
                    if let Ok(sample) = ImageSurface::create_from_png(&mut png.as_slice()) {
                        let scale = f64::from(text::picture_scale());
                        let points = f64::from(sample.width()) / scale;
                        let fit = (self.inner() / points).min(1.0) / scale;
                        let _ = self.cr.save();
                        self.cr.translate(self.pad, self.y);
                        self.cr.scale(fit, fit);
                        self.ink(self.colors.ink);
                        let _ = self.cr.mask_surface(&sample, 0.0, 0.0);
                        let _ = self.cr.restore();
                        self.y += f64::from(sample.height()) * fit;
                    }
                }
                Part::Segments(segments) => self.segments(segments, block.color),
                Part::Sizes(sizes) => self.sizes(sizes, block.color),
                Part::Fields(fields, columns) => self.fields(fields, *columns),
                Part::Source { host, rest, address } => {
                    let inner = self.inner();
                    let label = self.layout("10", "下載自", inner);
                    self.y += self.text(&label, self.pad, self.y, self.colors.ink_3, None) + 2.0;
                    let layout = self.layout("Semibold 14", host, inner);
                    self.y += self.text(&layout, self.pad, self.y, block.color, Some(host)) + 1.0;
                    let layout = self.layout("10.5", rest, inner);
                    layout.set_height(-1);
                    layout.set_ellipsize(pango::EllipsizeMode::Middle);
                    self.y += self.text(&layout, self.pad, self.y, self.colors.ink_3, Some(address));
                }
            }
        }
    }

    /// One large figure with its unit after it and a note at the right, on one baseline.
    pub(super) fn hero(
        &mut self,
        value: Option<&str>,
        unit: Option<&str>,
        trailing: Option<&str>,
        small: bool,
        color: Rgb,
    ) {
        let inner = self.inner();
        let big = if small { "Semibold 15" } else { "Semibold 26" };
        let value = value.map(|value| self.layout(big, value, inner));
        let baseline = |layout: &pango::Layout| f64::from(layout.baseline()) / f64::from(pango::SCALE);
        let top = self.y;
        let line = value.as_ref().map_or(0.0, baseline);
        let mut x = self.pad;
        let mut height = 0.0;
        if let Some(layout) = &value {
            layout.set_width(-1);
            let copied = layout.text().to_string();
            height = self.text(layout, x, top, color, Some(&copied));
            x += f64::from(layout.pixel_size().0) + 6.0;
        }
        if let Some(unit) = unit {
            let layout = self.layout("11.5", unit, inner);
            layout.set_width(-1);
            let y = top + (line - baseline(&layout)).max(0.0);
            height = f64::max(
                height,
                y - top + self.text(&layout, x, y, self.colors.ink_3, None),
            );
        }
        if let Some(trailing) = trailing {
            let layout = self.layout("11.5", trailing, inner);
            layout.set_width(-1);
            let width = f64::from(layout.pixel_size().0);
            let y = top + (line - baseline(&layout)).max(0.0);
            height = f64::max(
                height,
                y - top
                    + self.text(
                        &layout,
                        self.width - self.pad - width,
                        y,
                        self.colors.ink,
                        Some(trailing),
                    ),
            );
        }
        self.y += height;
    }

    /// Figures side by side, each over its label.
    pub(super) fn specs(&mut self, specs: &[Spec], color: Rgb) {
        let column = (self.inner() - 4.0 * (specs.len() as f64 - 1.0)) / specs.len() as f64;
        let mut tallest: f64 = 0.0;
        for (index, spec) in specs.iter().enumerate() {
            let x = self.pad + index as f64 * (column + 4.0);
            // Text too wide for its column is set smaller, and at the smallest on two lines.
            let fitted = |text: &str, sizes: &[f64]| {
                let set = |size: f64, lines: i32| {
                    let layout = self.layout(&format!("Semibold {size}"), text, column);
                    layout.set_alignment(pango::Alignment::Center);
                    layout.set_height(-lines);
                    layout.set_ellipsize(pango::EllipsizeMode::End);
                    layout
                };
                let smallest = sizes[sizes.len() - 1];
                sizes
                    .iter()
                    .map(|size| set(*size, 1))
                    .find(|layout| !layout.is_ellipsized())
                    .unwrap_or_else(|| set(smallest, 2))
            };
            let value = fitted(&spec.value, &[15.0, 13.0, 11.0]);
            let label = fitted(&spec.label, &[8.5, 7.5]);
            let ink = if spec.colored { color } else { self.colors.ink };
            let mut y = self.y;
            y += self.text(&value, x, y, ink, Some(&spec.value)) + 1.0;
            y += self.text(&label, x, y, self.colors.ink_3, None);
            tallest = tallest.max(y - self.y);
        }
        self.y += tallest;
    }

    pub(super) fn bar(&self, x: f64, y: f64, width: f64, height: f64, (r, g, b, a): (f64, f64, f64, f64)) {
        if width <= 0.0 {
            return;
        }
        self.cr.set_source_rgba(r, g, b, a);
        text::rounded_rectangle(self.cr, x, y, width, height, (height / 2.0).min(2.0));
        let _ = self.cr.fill();
    }

    pub(super) fn shade(&self, shade: Shade, color: Rgb) -> (f64, f64, f64, f64) {
        let (r, g, b) = self.colors.ink;
        match shade {
            Shade::Accent => (color.0, color.1, color.2, 1.0),
            Shade::Fill => (r, g, b, 0.35),
            Shade::Track => (r, g, b, 0.12),
        }
    }

    pub(super) fn segments(&mut self, segments: &[(f64, Shade)], color: Rgb) {
        let total: f64 = segments.iter().map(|(amount, _)| amount).sum();
        let room = self.inner() - 2.0 * (segments.len() as f64 - 1.0);
        let mut x = self.pad;
        for (amount, shade) in segments {
            let width = (room * amount / total.max(1.0)).max(1.0);
            self.bar(x, self.y, width, 4.0, self.shade(*shade, color));
            x += width + 2.0;
        }
        self.y += 4.0;
    }

    /// Sizes as bars as long as each is of the largest, between its label and its size.
    pub(super) fn sizes(&mut self, sizes: &[(String, u64, Shade)], color: Rgb) {
        let largest = sizes.iter().map(|(_, size, _)| *size).max().unwrap_or(0).max(1) as f64;
        let inner = self.inner();
        for (index, (label, size, shade)) in sizes.iter().enumerate() {
            if index > 0 {
                self.y += 6.0;
            }
            let label = self.layout("10.5", label, 84.0);
            label.set_height(-1);
            label.set_ellipsize(pango::EllipsizeMode::End);
            let height = self.text(&label, self.pad, self.y, self.colors.ink_3, None);
            let text = fileinfo::size_text(*size);
            let figure = self.layout("Medium 11", &text, 70.0);
            figure.set_alignment(pango::Alignment::Right);
            self.text(
                &figure,
                self.pad + inner - 70.0,
                self.y,
                self.colors.ink,
                Some(&text),
            );
            let (bar_x, bar_width) = (self.pad + 94.0, inner - 94.0 - 80.0);
            let middle = self.y + height / 2.0 - 1.5;
            self.bar(bar_x, middle, bar_width, 3.0, self.shade(Shade::Track, color));
            self.bar(
                bar_x,
                middle,
                bar_width * *size as f64 / largest,
                3.0,
                self.shade(*shade, color),
            );
            self.y += height;
        }
    }

    /// A label over its value, `width` wide, returning its height.
    pub(super) fn field(&mut self, field: &Field, x: f64, y: f64, width: f64) -> f64 {
        let label = self.layout("10", &field.label, width);
        let mut height = self.text(&label, x, y, self.colors.ink_3, None) + 2.0;
        let value = self.layout("11.5", &field.value, width);
        height += self.text(&value, x, y + height, self.colors.ink, Some(&field.value));
        height
    }

    /// Fields `columns` to a row, those too long for a column a row each.
    pub(super) fn fields(&mut self, fields: &[Field], columns: usize) {
        let inner = self.inner();
        let column = (inner - 12.0 * (columns as f64 - 1.0)) / columns as f64;
        let mut rows: Vec<Vec<&Field>> = Vec::new();
        let mut row = Vec::new();
        for field in fields {
            if field.wide {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                rows.push(vec![field]);
                continue;
            }
            row.push(field);
            if row.len() == columns {
                rows.push(std::mem::take(&mut row));
            }
        }
        if !row.is_empty() {
            rows.push(row);
        }
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                self.y += 10.0;
            }
            let mut tallest: f64 = 0.0;
            for (at, field) in row.iter().enumerate() {
                let (x, width) = if field.wide {
                    (self.pad, inner)
                } else {
                    (self.pad + at as f64 * (column + 12.0), column)
                };
                tallest = tallest.max(self.field(field, x, self.y, width));
            }
            self.y += tallest;
        }
    }

    /// A picture's proportions as a frame, its width over it and its height beside it,
    /// returning how tall it is.
    pub(super) fn frame(&mut self, (width, height): (u64, u64), x: f64, y: f64) -> f64 {
        let scale = f64::min(104.0 / width as f64, 78.0 / height as f64);
        let (box_w, box_h) = (
            (width as f64 * scale).max(36.0),
            (height as f64 * scale).max(24.0),
        );
        let box_x = x + 32.0;
        let measure = |pen: &Self, text: &str| {
            let layout = pen.layout("Semibold 10", text, 200.0);
            layout.set_width(-1);
            layout
        };
        let (r, g, b) = self.colors.ink_3;
        let top = measure(self, &width.to_string());
        let (top_w, top_h) = top.pixel_size();
        let (top_w, top_h) = (f64::from(top_w), f64::from(top_h));
        self.cr.set_source_rgba(r, g, b, 0.6);
        self.cr
            .rectangle(box_x, y + top_h / 2.0, (box_w - top_w) / 2.0 - 4.0, 1.0);
        self.cr.rectangle(
            box_x + (box_w + top_w) / 2.0 + 4.0,
            y + top_h / 2.0,
            (box_w - top_w) / 2.0 - 4.0,
            1.0,
        );
        let _ = self.cr.fill();
        self.text(&top, box_x + (box_w - top_w) / 2.0, y, self.colors.ink, None);
        let box_y = y + top_h + 4.0;
        let side = measure(self, &height.to_string());
        let (side_w, side_h) = side.pixel_size();
        let (side_w, side_h) = (f64::from(side_w), f64::from(side_h));
        self.cr.set_source_rgba(r, g, b, 0.6);
        self.cr
            .rectangle(x + 14.0, box_y, 1.0, (box_h - side_h) / 2.0 - 3.0);
        self.cr.rectangle(
            x + 14.0,
            box_y + (box_h + side_h) / 2.0 + 3.0,
            1.0,
            (box_h - side_h) / 2.0 - 3.0,
        );
        let _ = self.cr.fill();
        self.text(
            &side,
            x + 14.5 - side_w / 2.0,
            box_y + (box_h - side_h) / 2.0,
            self.colors.ink,
            None,
        );
        self.cr.set_source_rgba(r, g, b, 0.6);
        text::rounded_rectangle(self.cr, box_x + 0.5, box_y + 0.5, box_w - 1.0, box_h - 1.0, 2.0);
        self.cr.set_line_width(1.0);
        let _ = self.cr.stroke();
        let megapixels = format!("{:.1} MP", width as f64 * height as f64 / 1e6);
        let inside = self.layout("10", &megapixels, box_w);
        inside.set_alignment(pango::Alignment::Center);
        let inside_h = f64::from(inside.pixel_size().1);
        self.text(
            &inside,
            box_x,
            box_y + (box_h - inside_h) / 2.0,
            self.colors.ink_3,
            None,
        );
        let dimensions = format!("{width} × {height}");
        self.spot(
            Rectangle::new((x, y).into(), (box_x + box_w - x, box_y + box_h - y).into()),
            &dimensions,
        );
        box_y + box_h - y
    }

    /// The folder it is in, its volume and how full that is.
    pub(super) fn location(&mut self, facts: &Facts) {
        let inner = self.inner();
        let path = facts.path.to_string_lossy();
        let folder = self.layout("10.5", &facts.folder, inner);
        self.y += self.text(&folder, self.pad, self.y, self.colors.ink_3, Some(&path)) + 6.0;
        let mut height: f64 = 0.0;
        // What is left of the line once the room free has its own: a long name ends in an ellipsis.
        let mut left = inner;
        if let Some(available) = &facts.available {
            let layout = self.layout("10.5", available, inner);
            layout.set_width(-1);
            let width = f64::from(layout.pixel_size().0);
            left = (inner - width - 12.0).max(0.0);
            height = self.text(
                &layout,
                self.pad + inner - width,
                self.y,
                self.colors.ink_3,
                Some(available),
            );
        }
        if !facts.volume.is_empty() {
            let volume = self.layout("10.5", &facts.volume, left);
            volume.set_ellipsize(pango::EllipsizeMode::End);
            volume.set_height(-1);
            height = height.max(self.text(&volume, self.pad, self.y, self.colors.ink_3, Some(&facts.volume)));
        }
        self.y += height;
        if let Some(used) = facts.used {
            self.y += 6.0;
            let ink = self.colors.ink;
            self.bar(self.pad, self.y, inner, 3.0, (ink.0, ink.1, ink.2, 0.12));
            self.bar(
                self.pad,
                self.y,
                inner * used.clamp(0.0, 1.0),
                3.0,
                (ink.0, ink.1, ink.2, 0.35),
            );
            self.y += 3.0;
        }
    }

    /// The note's field: its text, or what to type there, and the caret while it takes
    /// keys, with what the input method composes underlined.
    pub(super) fn note(&mut self) {
        let note = &self.look.note;
        let typing = note.caret.is_some();
        let inner = self.inner();
        let mut shown = note.text.clone();
        let caret = note.caret.unwrap_or(shown.len());
        shown.insert_str(caret, &note.preedit);
        let empty = shown.is_empty();
        let layout = self.layout("10.5", if empty { PLACEHOLDER } else { &shown }, inner - 18.0);
        layout.set_height(-NOTE_LINES);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        if !note.preedit.is_empty() {
            let attributes = pango::AttrList::new();
            let mut underline = pango::AttrInt::new_underline(pango::Underline::Single);
            underline.set_start_index(caret as u32);
            underline.set_end_index((caret + note.preedit.len()) as u32);
            attributes.insert(underline);
            layout.set_attributes(Some(&attributes));
        }
        let text_height = f64::from(layout.pixel_size().1);
        let (x, y, w, h) = (self.pad, self.y, inner, text_height + 10.0);
        let (r, g, b) = self.colors.ink;
        if typing {
            let [or, og, ob, _] = OUTLINE_COLOR.map(f64::from);
            let (sr, sg, sb) = self.colors.sheet;
            self.cr.set_source_rgba(sr, sg, sb, 0.85);
            text::rounded_rectangle(self.cr, x, y, w, h, f64::from(crate::radius::CONTROL));
            let _ = self.cr.fill();
            self.cr.set_source_rgba(or, og, ob, 0.7);
        } else {
            self.cr.set_source_rgba(r, g, b, 0.12);
        }
        text::rounded_rectangle(self.cr, x + 0.5, y + 0.5, w - 1.0, h - 1.0, f64::from(crate::radius::CONTROL) - 0.5);
        self.cr.set_line_width(1.0);
        let _ = self.cr.stroke();
        let color = if empty { self.colors.ink_3 } else { self.colors.ink };
        self.text(&layout, x + 9.0, y + 5.0, color, None);
        if typing {
            let at = if empty { 0 } else { caret + note.preedit.len() };
            let (strong, _) = layout.cursor_pos(at as i32);
            let scale = f64::from(pango::SCALE);
            self.cr.set_source_rgb(r, g, b);
            self.cr.rectangle(
                x + 9.0 + f64::from(strong.x()) / scale,
                y + 5.0 + f64::from(strong.y()) / scale,
                1.5,
                f64::from(strong.height()) / scale,
            );
            let _ = self.cr.fill();
        }
        self.spots
            .push((Rectangle::new((x, y).into(), (w, h).into()), Spot::Note));
        self.y += h;
        if let Some(error) = &note.error {
            let layout = self.layout("10", error, inner);
            self.y += 4.0 + self.text(&layout, self.pad, self.y + 4.0, RED, None);
        }
    }
}
