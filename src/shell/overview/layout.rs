//! Where the bar's parts are for the desktops there are, and what is drawn of them.

use super::*;

impl Nekoland {
    /// The desktops' bar, as on the Mac: a strip naming the desktops, the current one
    /// marked, with the add button at the right end; and the same bar opened up, each
    /// desktop shown small as it is, the current one ringed, named under its picture.
    pub(super) fn spaces_bar(&self, output: Rectangle<i32, Logical>) -> SpacesBar {
        let waits = text::icon_waits();
        let dark = self.menu_bar_dark();
        let colors = BarColors::new(dark);
        let count = self.workspaces.count();
        let active = self.workspaces.active;
        let names: Vec<String> = (0..count).map(|index| self.workspaces.name(index)).collect();
        let renaming = (self.overview.as_ref())
            .and_then(|overview| overview.renaming.as_ref())
            .map(|naming| match naming.preedit.is_empty() {
                true => (naming.index, naming.text.clone(), naming.chosen),
                // What is being composed replaces a chosen name, as typing would.
                false if naming.chosen => (naming.index, naming.preedit.clone(), false),
                false => (naming.index, format!("{}{}", naming.text, naming.preedit), false),
            });
        let scroll = self.overview.as_ref().and_then(|overview| overview.bar_scroll);
        let (tile_width, first, scroll, scroll_end) = bar_row(output.size.w, count, active, scroll);
        let tile_height = (tile_width * output.size.h / output.size.w.max(1)).max(1);
        let expanded_height = expanded_height(output);
        let font = text::font("Medium 10");

        let (strip, strip_items) = draw_strip(output, &names, active, &colors, &font);

        // Opened up: the pictures with their names, each centered top to bottom, and the add
        // button at the right end, a smaller picture of the wallpaper under a plus.
        let label_height = label_height(output.size.w);
        // The names under the pictures, as much larger as their line is.
        let label_font = text::font(&format!("Medium {}", 10 * label_height / LABEL_HEIGHT));
        let top = (expanded_height - tile_height - label_height) / 2;
        let mut thumbnails = Vec::with_capacity(count);
        let mut expanded_items = Vec::with_capacity(count + 1);
        let mut frames = Vec::with_capacity(count);
        // With room under it for the bar to swing past its height as it opens.
        let expanded = draw(output.size.w, expanded_height + expanded_height / 4, |cr| {
            colors.paint_glass(cr);
        });
        // A desktop with a wallpaper other than the one drawn now shows its own picture of
        // it, which its frame carries, under its windows.
        let own_wallpapers: Vec<Option<cairo::ImageSurface>> = (0..count)
            .map(|index| {
                let path = self.overview_own_wallpaper(index)?;
                wallpaper_tile(&path, tile_width, tile_height)
            })
            .collect();
        let mut x = first;
        for (index, name) in names.iter().enumerate() {
            let tile = Rectangle::new(Point::from((x, top)), Size::from((tile_width, tile_height)));
            let label = Rectangle::new(
                Point::from((x, top + tile_height + 4)),
                Size::from((tile_width, label_height - 4)),
            );
            let typed = (renaming.as_ref())
                .filter(|(at, ..)| *at == index)
                .map(|(_, typed, chosen)| (typed.as_str(), *chosen));
            let wallpaper = own_wallpapers[index].as_ref();
            let sizes = (tile.size, label_height);
            frames.extend(draw_frame(&colors, sizes, wallpaper, index == active, name, typed, &label_font));
            thumbnails.push(Rectangle::new(output.loc + tile.loc, tile.size));
            expanded_items.push(BarItem {
                rect: Rectangle::new(output.loc + tile.loc, tile.size),
                action: BarAction::Switch(index),
            });
            expanded_items.push(BarItem {
                rect: Rectangle::new(output.loc + label.loc, label.size),
                action: BarAction::Rename(index),
            });
            x += tile_width + THUMBNAIL_GAP;
        }
        let full_height = thumbnail_height(output);
        let add_size = Size::from((add_width(output.size.w), (f64::from(full_height) * ADD_SIZE).round() as i32));
        let add = Rectangle::new(
            output.loc + Point::from((output.size.w - add_size.w - ADD_MARGIN, top + (tile_height - add_size.h) / 2)),
            add_size,
        );
        let plus = draw_add_plus(add.size);
        // First, over desktops scrolled under it.
        expanded_items.insert(0, BarItem {
            rect: add,
            action: BarAction::Add,
        });

        let close = draw_close(&colors);

        SpacesBar {
            area: output,
            clear: draw(1, 1, |_| {}),
            strip,
            expanded,
            strip_items,
            expanded_items,
            thumbnails,
            frames,
            add,
            plus,
            close,
            scroll,
            scroll_end,
            waiting: text::icon_waits() != waits,
        }
    }

    /// How far the desktops' bar is opened up, 0 to 1.
    pub fn overview_expansion(&self) -> f64 {
        self.overview.as_ref().map_or(0.0, |overview| overview.expansion)
    }

    /// Where each desktop's live picture is in the opened-up bar, on its way to its place:
    /// along the bar as desktops come and go, and down from above the screen as it opens up.
    pub fn overview_thumbnails(&self) -> Vec<(usize, Rectangle<i32, Logical>)> {
        self.overview.as_ref().map_or_else(Vec::new, |overview| {
            let away = 1.0 - overview.swing;
            let dragged = overview.desktop_drag.as_ref().filter(|drag| drag.moving);
            (overview.bar.thumbnails.iter().zip(&overview.glides).enumerate())
                .map(|(index, (place, (x, ..)))| {
                    let above = place.loc.y + place.size.h + label_height(overview.bar.area.size.w) + FRAME_MARGIN - overview.bar.area.loc.y;
                    let y = place.loc.y - (f64::from(above) * away).round() as i32;
                    let x = match dragged.filter(|drag| drag.index == index) {
                        Some(drag) => drag.x - drag.grab,
                        None => *x,
                    };
                    (index, Rectangle::new(Point::from((x.round() as i32, y)), place.size))
                })
                .collect()
        })
    }

    /// Where the add button shows the wallpaper, coming in from the right as the bar opens
    /// up, and the plus that goes over it.
    pub fn overview_add_button(&self) -> Option<(Rectangle<i32, Logical>, &Picture)> {
        let overview = self.overview.as_ref()?;
        let bar = &overview.bar;
        let right = bar.area.loc.x + bar.area.size.w;
        let away = f64::from(right - bar.add.loc.x) * (1.0 - overview.swing);
        let rect = Rectangle::new(bar.add.loc + Point::from((away.round() as i32, 0)), bar.add.size);
        Some((rect, bar.plus.as_ref()?))
    }

    /// Where the desktops' row ends, short of the add button, when the bar is opened up.
    pub fn overview_row_end(&self) -> Option<i32> {
        let add = self.overview.as_ref()?.bar.add;
        Some(add.loc.x - THUMBNAIL_GAP / 2)
    }

    /// The close button on the desktop the pointer is on, and where it is.
    pub fn overview_close_button(&self) -> Option<(Rectangle<i32, Logical>, &Picture)> {
        let overview = self.overview.as_ref()?;
        let index = overview.hovered_desktop?;
        let picture = overview.bar.close.as_ref()?;
        let (_, rect) = self
            .overview_thumbnails()
            .into_iter()
            .find(|(at, _)| *at == index)?;
        Some((close_button_rect(rect), picture))
    }

    /// Where the desktops' bar is right now: as tall as the menu bar closed, growing down
    /// as it opens up.
    pub fn overview_panel(&self) -> Option<Rectangle<i32, Logical>> {
        let overview = self.overview.as_ref()?;
        let output = self
            .space
            .outputs()
            .next()
            .and_then(|output| self.space.output_geometry(output))?;
        let grown = f64::from(expanded_height(output) - MENU_BAR_HEIGHT) * overview.swing;
        Some(Rectangle::new(
            output.loc,
            Size::from((output.size.w, MENU_BAR_HEIGHT + grown.round() as i32)),
        ))
    }

    /// How far the menu bar's content has gone up off the screen, 0 to 1: away as the
    /// overview opens, and back as it ends, once the desktops' names have gone.
    pub fn overview_menu_away(&self) -> f64 {
        self.overview.as_ref().map_or(0.0, |overview| overview.menu_away)
    }

    /// The desktops' bar: the menu bar's pane of glass grown down, the names fading out on
    /// it, and the desktops' frames coming down with their pictures.
    pub fn overview_overlays(&self) -> Vec<Overlay<'_>> {
        let (Some(overview), Some(panel)) = (&self.overview, self.overview_panel()) else {
            return Vec::new();
        };
        // The applications shown other than in the overview cover it whole.
        if overview
            .apps
            .as_ref()
            .is_some_and(|apps| apps.style() != crate::config::AppsView::Overview)
        {
            return Vec::new();
        }
        let expansion = overview.expansion;
        let mut overlays = Vec::new();
        // What the input method offers for a name being typed, under its field.
        if let Some((naming, picture)) = overview
            .renaming
            .as_ref()
            .and_then(|naming| Some((naming, &naming.candidates.as_ref()?.1)))
        {
            let field = overview.bar.expanded_items.iter().find(|item| matches!(item.action, BarAction::Rename(index) if index == naming.index));
            if let Some(field) = field {
                let right = overview.bar.area.loc.x + overview.bar.area.size.w - picture.size.w;
                let x = (field.rect.loc.x + field.rect.size.w / 2 - picture.size.w / 2).clamp(overview.bar.area.loc.x, right);
                overlays.push(Overlay {
                    fade: 1.0,
                    id: &naming.candidates_id,
                    rect: Rectangle::new(Point::from((x, field.rect.loc.y + field.rect.size.h + 4)), picture.size),
                    glass: None,
                    alpha: 1.0,
                    picture,
                });
            }
        }
        // Each desktop's ring and name, where its picture is, cut off where the bar ends.
        let shown = panel.loc.y + panel.size.h;
        let row_end = self.overview_row_end().unwrap_or(i32::MAX);
        for ((_, place), (picture, (.., id))) in
            (self.overview_thumbnails().into_iter()).zip(overview.bar.frames.iter().zip(&overview.glides))
        {
            let loc = place.loc - Point::from((FRAME_MARGIN, FRAME_MARGIN));
            let height = picture.size.h.min(shown - loc.y);
            let width = picture.size.w.min(row_end - loc.x);
            if expansion > 0.0 && height > 0 && width > 0 {
                overlays.push(Overlay {
                    fade: 1.0,
                    id,
                    rect: Rectangle::new(loc, Size::from((width, height))),
                    glass: None,
                    alpha: expansion as f32,
                    picture,
                });
            }
        }
        // Over the applications the bar only opens up and closes: the names are not shown.
        let names = if overview.apps.is_some() {
            0.0
        } else if overview.closing {
            // Gone by halfway, when the menu bar's content starts back.
            overview.names_at_close * (overview.progress() * 2.0 - 1.0).max(0.0)
        } else {
            // In once the menu bar's content is halfway gone.
            let shown = overview.started.elapsed().as_secs_f64() / MENU_SLIDE.as_secs_f64() * 2.0 - 1.0;
            let shown = if self.config.animations { shown.clamp(0.0, 1.0) } else { 1.0 };
            (1.0 - expansion) * shown
        };
        if let Some(picture) = overview.bar.strip.as_ref().filter(|_| names > 0.0) {
            overlays.push(Overlay {
                fade: 1.0,
                id: &overview.strip_id,
                rect: panel,
                glass: None,
                alpha: names as f32,
                picture,
            });
        }
        // The menu bar's content brings its own tint while it is there.
        let menu = if self.config.menu_bar_background {
            // Cut where the menu bar's picture is, so that no line is left between them.
            MENU_BAR_HEIGHT - (f64::from(MENU_BAR_HEIGHT) * self.overview_menu_away()).round() as i32
        } else {
            0
        };
        if let Some(picture) = overview.bar.expanded.as_ref().filter(|_| panel.size.h > menu) {
            overlays.push(Overlay {
                fade: 1.0,
                id: &overview.expanded_id,
                rect: Rectangle::new(panel.loc + Point::from((0, menu)), panel.size - Size::from((0, menu))),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        if let Some(picture) = &overview.bar.clear {
            overlays.push(Overlay {
                fade: 1.0,
                id: &overview.glass_id,
                rect: panel,
                glass: Some((Tier::Bar, 0)),
                alpha: 1.0,
                picture,
            });
        }
        overlays
    }

    /// What dropping something at a position on the opened-up bar would do.
    pub(crate) fn overview_bar_action(&self, pos: Point<f64, Logical>) -> Option<BarAction> {
        self.overview
            .as_ref()?
            .bar
            .expanded_items
            .iter()
            .find(|item| item.rect.to_f64().contains(pos))
            .map(|item| item.action)
    }
}
