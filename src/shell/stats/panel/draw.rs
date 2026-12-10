//! How a panel is drawn: its wells, cells, cards and rows, the fans, the footer and the
//! summary of all modules.

use super::*;

pub(in super::super) fn label_font() -> pango::FontDescription {
    font("Bold", 6.5)
}

/// A name stood on end beside a line or bars, a letter a line.
pub(in super::super) fn standing_font() -> pango::FontDescription {
    font("Bold", 6.0)
}

/// Where the text in a well starts, its padding in from its left edge.
pub(in super::super) fn text_left(well: Rectangle<i32, Logical>) -> f64 {
    f64::from(well.loc.x + PADDING)
}

/// Where the text in a well ends, its padding in from its right edge.
pub(in super::super) fn text_right(well: Rectangle<i32, Logical>) -> f64 {
    f64::from(well.loc.x + well.size.w - PADDING)
}

/// A well's title: words at its left and at its right, small and faint.
pub(in super::super) fn well_title(cr: &Context, colors: &Colors, well: Rectangle<i32, Logical>, left: &str, right: &str) {
    let small = font("", 9.0);
    let center = f64::from(well.loc.y + 18);
    show_text(cr, left, &small, text_left(well), center, colors.ink_3);
    show_right(cr, right, &small, (text_right(well), center), colors.ink_3);
}

/// The readings without a most, a name over its value, `columns` to a row from `left`, in
/// cells across `width`.
pub(in super::super) fn draw_cells(cr: &Context, colors: &Colors, facts: &[(String, String)], columns: usize, (left, top): (f64, f64), width: f64) {
    let (small, label) = (font("", 9.0), font("", 10.0));
    let cell = width / columns as f64;
    for (index, (name, value)) in facts.iter().enumerate() {
        let at = left + cell * (index % columns) as f64;
        let top = top + f64::from(FACT_ROW) * (index / columns) as f64;
        show_line(cr, name, &small, (at, top + 11.0, cell - 8.0), colors.ink_3);
        show_line(cr, value, &label, (at, top + 27.0, cell - 8.0), colors.ink);
    }
}

/// A module's panel's first well: its title, its value, its line under the most it may be,
/// sliding as far as `slide` and holding `capacity` readings, and its rails.
pub(in super::super) fn draw_hero(cr: &Context, colors: &Colors, module: Module, content: &Content, hero: Rectangle<i32, Logical>, (slide, capacity): (f64, usize)) {
    let inner = WIDTH - PADDING * 2;
    let (small, label, big) = (font("", 9.0), font("", 10.0), font("600", 20.0));
    draw_well(cr, colors, hero, f64::from(radius::WELL));
    well_title(cr, colors, hero, module.title(), &content.meta);
    let value_center = f64::from(hero.loc.y + TITLE_ROW + 14);
    let value_color = content.value_level.map_or(colors.ink, |level| level_mix(level, slide, colors.ink));
    show_text(cr, &content.value, &big, text_left(hero), value_center, value_color);
    if let Some(second) = &content.second {
        let at = text_left(hero) + f64::from(text_size(&content.value, &big).0) + 12.0;
        show_text(cr, second, &label, at, value_center + 3.0, colors.ink_3);
    }
    // The line's top is the most it may be, said over it, as the rails under it are measured.
    let chart = rect(hero.loc.x + PADDING, hero.loc.y + TITLE_ROW + 32 + LIMIT_ROW, inner - PADDING * 2, HERO_CHART);
    let (x, cy, w, h) = to_f64(chart);
    show_text(cr, &content.limit, &small, x, cy - 8.0, colors.ink_3);
    cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.2);
    cr.set_line_width(1.0);
    cr.set_dash(&[2.0, 3.0], 0.0);
    cr.move_to(x, cy + 0.5);
    cr.line_to(x + w, cy + 0.5);
    let _ = cr.stroke();
    cr.set_dash(&[], 0.0);
    let area = (x, cy + 2.0, w, h - 2.0);
    if let Some(second) = &content.chart.1 {
        draw_line(cr, area, second, capacity, slide, colors.ink_3, 1.5, false);
    }
    draw_line(cr, area, &content.chart.0, capacity, slide, colors.ink, 1.5, true);
    let mut rail_y = cy + h + f64::from(GAP);
    for rail in &content.rails {
        draw_rail(cr, colors, rail, (x, rail_y, w), slide);
        rail_y += f64::from(rail.height());
    }
}

/// A block's well: its title, its rails as far as `slide`, and its readings in cells across
/// `cell_width`.
pub(in super::super) fn draw_block(cr: &Context, colors: &Colors, block: &Block, well: Rectangle<i32, Logical>, (slide, cell_width): (f64, f64)) {
    let label = font("", 10.0);
    draw_well(cr, colors, well, f64::from(radius::WELL));
    if let Some((left, right)) = &block.title {
        well_title(cr, colors, well, left, right);
    }
    let mut block_y = f64::from(well.loc.y + if block.title.is_some() { TITLE_ROW } else { 6 });
    for rail in &block.rails {
        draw_rail(cr, colors, rail, (text_left(well), block_y, cell_width), slide);
        block_y += f64::from(rail.height());
    }
    draw_cells(cr, colors, &block.facts, block.columns(cell_width, &label), (text_left(well), block_y), cell_width);
}

/// A drive's card: its icon and name, its state and health at the right, colored when it
/// needs attention, its mounts' rails as far as `slide`, and its readings.
pub(in super::super) fn draw_card(cr: &Context, colors: &Colors, card: &Card, well: Rectangle<i32, Logical>, (slide, cell_width): (f64, f64)) {
    let small = font("", 9.0);
    draw_well(cr, colors, well, f64::from(radius::WELL));
    let center = f64::from(well.loc.y + 18);
    let (words, figure) = &card.state;
    let figure_color = if card.level >= WARN { level_color(card.level, colors.ink) } else { colors.ink_3 };
    let mut right = text_right(well);
    show_right(cr, figure, &small, (right, center), figure_color);
    right -= f64::from(text_size(figure, &small).0);
    show_right(cr, words, &small, (right, center), colors.ink_3);
    right -= f64::from(text_size(words, &small).0);
    let icon_size = f64::from(DRIVE_ICON);
    if let Some(icon) = text::named_icon(card.icon, "", DRIVE_ICON, colors.ink_3) {
        cr.save().ok();
        cr.translate(text_left(well), center - icon_size / 2.0);
        crate::stacks::paint_fitted(cr, &icon, icon_size, 1.0);
        cr.restore().ok();
    }
    let name_left = text_left(well) + icon_size + 6.0;
    show_line(cr, &card.name, &small, (name_left, center, right - name_left - 8.0), colors.ink_3);
    let mut rail_y = f64::from(well.loc.y + TITLE_ROW);
    for rail in &card.rails {
        draw_rail(cr, colors, rail, (text_left(well), rail_y, cell_width), slide);
        rail_y += f64::from(rail.height());
    }
    draw_cells(cr, colors, &card.facts, 3, (text_left(well), rail_y), cell_width);
}

/// The busiest processes' well under `heading`: each one's icon, name and amount, its share
/// drawn as the row's length, as the task manager draws it.
pub(in super::super) fn draw_process_rows(cr: &Context, colors: &Colors, well: Rectangle<i32, Logical>, heading: &str, rows: &[ProcessRow]) {
    let inner = WIDTH - PADDING * 2;
    let label = font("", 10.0);
    draw_well(cr, colors, well, f64::from(radius::WELL));
    well_title(cr, colors, well, "程序", heading);
    for (index, row) in rows.iter().enumerate() {
        let ProcessRow { name, amount: value, share, icon } = row;
        let row = rect(well.loc.x + INSET, well.loc.y + TITLE_ROW + DETAIL_ROW * index as i32 + 1, inner - INSET * 2, DETAIL_ROW - 2);
        let (x, top, w, h) = to_f64(row);
        let length = w * share;
        if length >= 1.0 {
            text::rounded_rectangle(cr, x, top, length, h, f64::from(radius::INNER).min(length / 2.0));
            cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.08);
            let _ = cr.fill();
        }
        let center = top + h / 2.0;
        let icon_size = f64::from(PROCESS_ICON);
        // An application's icon, as the Dock draws it; a process of none, the task
        // manager's icon for a process.
        let process = || text::named_icon(PROCESS_SYMBOL, "", PROCESS_ICON, colors.ink_3);
        if let Some(icon) = icon.clone().or_else(process) {
            cr.save().ok();
            cr.translate(text_left(well), center - icon_size / 2.0);
            crate::stacks::paint_fitted(cr, &icon, icon_size, 1.0);
            cr.restore().ok();
        }
        let name_left = text_left(well) + icon_size + 8.0;
        let value_width = f64::from(text_size(value, &label).0);
        show_line(cr, name, &label, (name_left, center, text_right(well) - name_left - value_width - 8.0), colors.ink);
        show_right(cr, value, &label, (text_right(well), center), colors.ink_3);
    }
}

impl Panel {
    /// Under `anchor`, kept on the output.
    pub(in super::super) fn under(anchor: Rectangle<i32, Logical>, output_width: i32) -> i32 {
        (anchor.loc.x + anchor.size.w / 2 - WIDTH / 2).min(output_width - WIDTH - 6).max(6)
    }

    pub(in super::super) fn new(view: View, x: i32) -> Self {
        Self {
            view,
            x,
            hovered: None,
            pressed: None,
            parts: Vec::new(),
            scroll: 0,
            fans_view: None,
            shown: None,
            picture: None,
            id: Id::new(),
        }
    }

    /// Draws the module's panel, its line sliding as far as `slide` and holding `capacity`
    /// readings.
    pub(in super::super) fn draw(&mut self, module: Module, content: &Content, shown: &Shown, (slide, capacity): (f64, usize)) {
        let colors = colors(shown.dark);
        let inner = WIDTH - PADDING * 2;
        let label = font("", 10.0);
        let cell_width = f64::from(inner - PADDING * 2);

        // Measured first: each well's place.
        let mut y = PADDING;
        let rails: i32 = content.rails.iter().map(Rail::height).sum();
        let below_chart = if rails > 0 { GAP + rails + 6 } else { PADDING };
        let hero = rect(PADDING, y, inner, TITLE_ROW + 32 + LIMIT_ROW + HERO_CHART + below_chart);
        y += hero.size.h + GAP;
        let blocks: Vec<(&Block, Rectangle<i32, Logical>)> = content
            .blocks
            .iter()
            .filter(|block| !block.is_empty())
            .map(|block| {
                let well = rect(PADDING, y, inner, block.height(cell_width, &label));
                y += well.size.h + GAP;
                (block, well)
            })
            .collect();
        let cards: Vec<(&Card, Rectangle<i32, Logical>)> = content
            .cards
            .iter()
            .map(|card| {
                let well = rect(PADDING, y, inner, card.height());
                y += well.size.h + GAP;
                (card, well)
            })
            .collect();
        let cores = content.cores.as_ref().map(|_| {
            let well = rect(PADDING, y, inner, TITLE_ROW + CORES_HEIGHT + PADDING);
            y += well.size.h + GAP;
            well
        });
        let slider_height = |reveal: f64| (f64::from(LIST_ROW) * reveal).round() as i32;
        let fan_rows: i32 = content.fans.iter().map(|fan| LIST_ROW + slider_height(fan.5)).sum();
        let fans = (!content.fans.is_empty()).then(|| {
            let well = rect(PADDING, y, inner, TITLE_ROW + fan_rows + INSET);
            y += well.size.h + GAP;
            well
        });
        self.place_fan_rows(content, fans);
        let processes = content.processes.as_ref().map(|(_, rows)| {
            let well = rect(PADDING, y, inner, TITLE_ROW + DETAIL_ROW * rows.len() as i32 + INSET);
            y += well.size.h + GAP;
            well
        });
        // Kept to the screen under the bar by scrolling from the disks, else the processes,
        // else all under the line, down to the footer.
        let below_hero = hero.loc.y + hero.size.h + GAP;
        let top = cards.first().map(|(_, well)| well.loc.y).or_else(|| processes.map(|well| well.loc.y)).unwrap_or(below_hero);
        let bottom = (y - GAP).max(top);
        let cut = (self.footer_at(y) - shown.room).clamp(0, (bottom - top - LIST_ROW * 2).max(0));
        self.scroll = self.scroll.clamp(0, cut);
        let scrolled = Scrolled { top, bottom, view: bottom - top - cut, scroll: self.scroll };
        let height = self.footer_at(y - cut);
        let Some((surface, cr)) = draw_panel(WIDTH, height, shown.dark, radius::PANEL) else {
            return;
        };
        draw_hero(&cr, &colors, module, content, hero, (slide, capacity));
        for (block, well) in &blocks {
            paint_well(&cr, scrolled, well.loc.y, || draw_block(&cr, &colors, block, *well, (slide, cell_width)));
        }
        for (card, well) in &cards {
            paint_well(&cr, scrolled, well.loc.y, || draw_card(&cr, &colors, card, *well, (slide, cell_width)));
        }
        if let (Some(well), Some((values, said))) = (cores, &content.cores) {
            paint_well(&cr, scrolled, well.loc.y, || {
                draw_well(&cr, &colors, well, f64::from(radius::WELL));
                well_title(&cr, &colors, well, "核心", said);
                let area = rect(well.loc.x + PADDING, well.loc.y + TITLE_ROW, inner - PADDING * 2, CORES_HEIGHT);
                draw_columns(&cr, to_f64(area), values, 2.0, colors.ink, true);
            });
        }
        if let Some(well) = fans {
            paint_well(&cr, scrolled, well.loc.y, || self.draw_fan_rows(&cr, &colors, content, well, shown));
        }
        if let (Some(well), Some((heading, rows))) = (processes, &content.processes) {
            paint_well(&cr, scrolled, well.loc.y, || draw_process_rows(&cr, &colors, well, heading, rows));
        }
        if scrolled.cut() > 0 {
            let (length, view) = (f64::from(bottom - top), f64::from(scrolled.view));
            let at = f64::from(top) + f64::from(scrolled.scroll) * view / length;
            let x = f64::from(WIDTH - PADDING / 2) - 1.5;
            text::rounded_rectangle(&cr, x, at, 3.0, view * view / length, 1.5);
            cr.set_source_rgba(colors.ink.0, colors.ink.1, colors.ink.2, 0.3);
            let _ = cr.fill();
        }
        // The fans' rows, found where they are drawn.
        if let Some(well) = fans {
            let shift = scrolled.shift(well.loc.y);
            for (part, area) in &mut self.parts {
                if matches!(part, Part::FanMode(_) | Part::FanSpeed(_)) {
                    area.loc.y -= shift;
                }
            }
            self.fans_view = scrolled.holds(well.loc.y).then(|| rect(0, top, WIDTH, scrolled.view));
        }

        self.draw_footer(&cr, shown);
        drop(cr);
        self.picture = text::picture(surface);
    }

    /// Puts the fans' rows among the parts, in the fans' `well` where there is one: each fan's
    /// row, and under it its slider as far as it has opened.
    pub(in super::super) fn place_fan_rows(&mut self, content: &Content, fans: Option<Rectangle<i32, Logical>>) {
        let inner = WIDTH - PADDING * 2;
        let slider_height = |reveal: f64| (f64::from(LIST_ROW) * reveal).round() as i32;
        self.parts.retain(|(part, _)| !matches!(part, Part::FanMode(_) | Part::FanSpeed(_)));
        if let Some(well) = fans {
            let mut row_y = well.loc.y + TITLE_ROW;
            for (index, .., reveal) in &content.fans {
                let row = |at: i32, height: i32| rect(well.loc.x + INSET, at, inner - INSET * 2, height);
                self.parts.push((Part::FanMode(*index), row(row_y, LIST_ROW)));
                row_y += LIST_ROW;
                let height = slider_height(*reveal);
                if height > 0 {
                    self.parts.push((Part::FanSpeed(*index), row(row_y, height)));
                    row_y += height;
                }
            }
        }
    }

    /// The fans' well: each fan's row, which sets it by hand or lets it be, and under one set by
    /// hand its slider, grown open from under its row.
    pub(in super::super) fn draw_fan_rows(&self, cr: &Context, colors: &Colors, content: &Content, well: Rectangle<i32, Logical>, shown: &Shown) {
        let label = font("", 10.0);
        draw_well(cr, colors, well, f64::from(radius::WELL));
        well_title(cr, colors, well, "風扇", "");
        for (part, area) in &self.parts {
            let (index, center) = (match part {
                Part::FanMode(index) | Part::FanSpeed(index) => *index,
                _ => continue,
            }, f64::from(area.loc.y + area.size.h / 2));
            let Some((_, name, speed, manual, duty, reveal)) = content.fans.iter().find(|fan| fan.0 == index) else {
                continue;
            };
            let left = f64::from(area.loc.x + PADDING - INSET);
            let right = f64::from(area.loc.x + area.size.w - PADDING + INSET);
            if let Part::FanSpeed(_) = part {
                // Grown open from under its fan's row, clipped to how far it has come and
                // fading in with it.
                let (x, top, w, h) = to_f64(*area);
                let center = top + f64::from(LIST_ROW) / 2.0 - f64::from(LIST_ROW) * (1.0 - reveal) / 2.0;
                cr.save().ok();
                cr.rectangle(x, top, w, h);
                cr.clip();
                cr.push_group();
                let value = percent(*duty);
                let value_width = f64::from(text_size("100%", &label).0);
                show_right(cr, &value, &label, (right, center), colors.ink_3);
                let track = right - value_width - 12.0 - f64::from(FAN_KNOB) - left - f64::from(FAN_KNOB);
                draw_slider(cr, colors, shown.dark, (left + f64::from(FAN_KNOB), center, track), *duty);
                let _ = cr.pop_group_to_source();
                let _ = cr.paint_with_alpha(*reveal);
                cr.restore().ok();
                continue;
            }
            let color = draw_list_row(cr, colors, *area, manual.is_some() && shown.hovered == Some(*part));
            show_text(cr, name, &label, left, center, color);
            let shown_speed = match manual {
                Some(true) => format!("{speed} · 手動"),
                Some(false) => format!("{speed} · 自動"),
                None => speed.clone(),
            };
            show_right(cr, &shown_speed, &label, (right, center), color);
        }
    }

    /// The footer's two actions side by side at `y`, put among the parts, and the panel's
    /// height with them.
    pub(in super::super) fn footer_at(&mut self, y: i32) -> i32 {
        let half = (WIDTH - PADDING * 2) / 2;
        let action = |index: i32| rect(PADDING + half * index, y, half, LIST_ROW);
        self.parts.retain(|(part, _)| matches!(part, Part::Row(_) | Part::FanMode(_) | Part::FanSpeed(_)));
        self.parts.extend([(Part::Tasks, action(0)), (Part::Settings, action(1))]);
        y + LIST_ROW + PADDING
    }

    pub(in super::super) fn draw_footer(&self, cr: &Context, shown: &Shown) {
        let colors = colors(shown.dark);
        let label = font("", 10.0);
        for (part, area) in &self.parts {
            let text = match part {
                Part::Tasks => "開啟工作管理員",
                Part::Settings => "系統監控設定⋯",
                Part::Row(_) | Part::FanMode(_) | Part::FanSpeed(_) => continue,
            };
            let color = draw_list_row(cr, &colors, *area, shown.hovered == Some(*part));
            let (x, y, w, h) = to_f64(*area);
            show_text(cr, text, &label, x + (w - f64::from(text_size(text, &label).0)) / 2.0, y + h / 2.0, color);
        }
    }

    /// The panel of all the readings: a row each, with its value and its last minute, which
    /// opens its own panel.
    pub(in super::super) fn draw_summary(&mut self, stats: &Stats, modules: &[Module], shown: &Shown, (progress, config): (f64, &Config)) {
        let fahrenheit = config.stats_fahrenheit;
        let colors = colors(shown.dark);
        let inner = WIDTH - PADDING * 2;
        let value_font = font("Medium", 11.0);
        let small = font("", 9.0);
        let well = rect(PADDING, PADDING, inner, INSET * 2 + SUMMARY_ROW * modules.len() as i32);
        self.parts = modules
            .iter()
            .enumerate()
            .map(|(index, module)| {
                (Part::Row(*module), rect(PADDING + INSET, PADDING + INSET + SUMMARY_ROW * index as i32, inner - INSET * 2, SUMMARY_ROW))
            })
            .collect();
        let height = self.footer_at(well.loc.y + well.size.h + GAP);
        let Some((surface, cr)) = draw_panel(WIDTH, height, shown.dark, radius::PANEL) else {
            return;
        };
        draw_well(&cr, &colors, well, f64::from(radius::WELL));
        for (part, area) in &self.parts {
            let Part::Row(module) = *part else {
                continue;
            };
            let color = draw_list_row(&cr, &colors, *area, shown.hovered == Some(*part));
            let (x, y, w, h) = to_f64(*area);
            let center = y + h / 2.0;
            let text_x = x + f64::from(PADDING - INSET);
            // The name over its value, which is what is looked for.
            cr.push_group();
            show_text(&cr, module.title(), &small, text_x, center - 9.0, color);
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(0.6);
            let value = match (module, stats.sample.as_ref()) {
                (Module::Network, Some(sample)) => {
                    let rate = |bytes: f64| if config.stats_network_bits { bits_text(bytes) } else { speed_text(bytes) };
                    sample.network.as_ref().map(|net| format!("↓ {} ↑ {}", rate(net.received), rate(net.sent))).unwrap_or_default()
                }
                (Module::Sensors, Some(sample)) => {
                    sample.bar_reading().map(|(_, reading)| reading.text(reading.value, fahrenheit, true)).unwrap_or_default()
                }
                _ => percent(stats.fraction(module, progress)),
            };
            show_text(&cr, &value, &value_font, text_x, center + 8.0, color);
            let chevron = x + w - 14.0;
            draw_chevron(&cr, chevron, center, 0.0, color);
            let (chart_w, chart_h) = (f64::from(SUMMARY_CHART.0), f64::from(SUMMARY_CHART.1));
            let chart = (chevron - 10.0 - chart_w, center - chart_h / 2.0, chart_w, chart_h);
            let history = stats.history(module);
            let (capacity, slide) = (module.history(config), stats.slide(module, progress));
            match module {
                Module::Network | Module::Disk => {
                    let scale = if module == Module::Disk { config.stats_disk_chart_scale } else { config.stats_network_chart_scale };
                    let (first, second) = scaled(&history[history.len().saturating_sub(capacity + 1)..], scale);
                    cr.push_group();
                    draw_line(&cr, chart, &second, capacity, slide, color, 1.0, false);
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha(0.5);
                    draw_line(&cr, chart, &first, capacity, slide, color, 1.0, true);
                }
                _ => {
                    let values: Vec<f64> = history.iter().map(|(value, _)| *value).collect();
                    draw_line(&cr, chart, &values, capacity, slide, color, 1.0, true);
                }
            }
        }
        self.draw_footer(&cr, shown);
        drop(cr);
        self.picture = text::picture(surface);
    }
}
