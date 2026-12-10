//! What the applications' page hands the renderer: its pages, the open folder's strip,
//! the search field, and how far each is zoomed.

use super::*;

impl Nekoland {
    /// What the view puts on screen in front of the desktops' bar, front first, and the
    /// glass that goes behind everything.
    pub fn apps_scene(&self) -> AppsScene<'_> {
        let nothing = AppsScene {
            front: Vec::new(),
            backdrop: None,
        };
        let Some(apps) = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()) else {
            return nothing;
        };
        let (Some(layout), Some(output)) = (apps.layout, self.output_area()) else {
            return nothing;
        };
        // The output as the view has it, before it is enlarged.
        let area = Rectangle::new(output.loc, output.size.to_f64().downscale(layout.zoom).to_i32_round());
        // Out as it came in: with the overview it is part of, as that closes.
        let leaving = self.overview.as_ref().and_then(crate::overview::Overview::leaving);
        let fade = apps.fade().min(leaving.map_or(1.0, |leaving| leaving as f32));
        let stock = &self.app_stock;
        let seen = (f64::from(area.loc.x), f64::from(area.loc.x + area.size.w));
        let mut front: Vec<Overlay<'_>> = Vec::new();
        let mut layers = Vec::new();
        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
        if let (true, Some(held), Some(picture), Some(pos)) =
            (apps.style.is_list(), &apps.held, &apps.held_picture, pointer)
        {
            front.push(Overlay {
                fade: 1.0,
                id: &apps.ids[0],
                rect: Rectangle::new((pos - held.grab).to_i32_round(), picture.size),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        if let (false, Some(held)) = (apps.style.is_list(), &apps.held) {
            let wanted = apps.wanted(held.entry);
            layers.push(Layer::Sprites(
                stock.held(&wanted, &held.id, held.at, f64::from(HELD_SIZE)).into_iter().collect(),
            ));
        }
        if let (true, Some(picture)) = (apps.style.is_list(), &apps.list_picture) {
            front.push(Overlay {
                fade,
                id: &apps.ids[1],
                rect: Rectangle::new(layout.grid.loc, picture.size),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        // How far the pages have parted for the open folder, which they go dim by.
        let animated = self.config.animations;
        let folder = (apps.folder_shown(&layout))
            .map(|(open, place, out)| (open, place, if animated { out.clamp(0.0, 1.0) } else { 1.0 }))
            // It closes as the grid leaves, shut by half way, while the icons are still there.
            .map(|(open, place, out)| {
                let left = leaving.map_or(1.0, |leaving| (leaving * 2.0 - 1.0).max(0.0));
                (open, place, out * left)
            });
        let folder_fade = folder.as_ref().map_or(0.0, |(.., out)| *out as f32);
        if let Some((open, place, out)) = &folder {
            self.apps_folder_strip(apps, (*open, place, *out), seen, &mut front, &mut layers);
        }
        if !apps.style.is_list() {
            layers.extend(front.drain(..).map(Layer::Overlay));
            let parted = folder.as_ref().map(|(_, place, out)| (place, *out));
            let (sprites, dots) = self.apps_pages(apps, &layout, area, parted, leaving, fade);
            layers.push(Layer::Sprites(sprites));
            front.extend(dots);
        }
        // Out of the way of the rows that went up over it for a folder.
        let search_shown = match &folder {
            Some((_, place, _)) if place.up > 0 => 1.0 - folder_fade,
            _ => 1.0,
        };
        self.apps_search_overlays(apps, &layout, area, fade * search_shown, leaving, &mut front);
        // Behind its search field.
        if let (Some(sidebar), Some((_, picture))) = (layout.sidebar, &apps.sidebar_picture) {
            front.push(Overlay {
                fade,
                id: &apps.ids[5],
                rect: sidebar,
                glass: Some((Tier::Menu, list::SIDEBAR_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        let backdrop = Some(Backdrop {
            id: &apps.ids[3],
            rect: output,
            fade,
            tint: &apps.tint,
        });
        layers.extend(front.into_iter().map(Layer::Overlay));
        zoom_layers(&mut layers, &layout, &apps.ids[6]);
        AppsScene {
            front: layers,
            backdrop,
        }
    }

    /// The open folder's strip under its row, its applications within it, and its top
    /// and bottom, as far as the pages have parted for it.
    pub(super) fn apps_folder_strip<'a>(
        &'a self,
        apps: &'a AppGrid,
        (open, place, out): (&'a OpenFolder, &FolderPlace, f64),
        seen: (f64, f64),
        front: &mut Vec<Overlay<'a>>,
        layers: &mut Vec<Layer<'a>>,
    ) {
        let stock = &self.app_stock;
        // There to see well before the pages have parted all the way.
        let alpha = (out as f32 * 3.0).min(1.0);
        layers.extend(front.drain(..).map(Layer::Overlay));
        // The strip goes up with the rows above it, and is as tall as the pages have
        // parted; its applications go with it, and show only within it.
        let risen = f64::from(place.up) * (1.0 - out);
        let top = f64::from(place.panel.loc.y) + risen;
        let height = f64::from(place.panel.size.h) * out;
        let (left, width) = (f64::from(place.panel.loc.x), f64::from(place.panel.size.w));
        let sprites = stock.board(
            &Board {
                origin: place.grid.loc.to_f64() + Point::from((0.0, risen)),
                pitch: place.pitch,
                seen,
                cells: &open.cells,
                glides: &open.glides,
                lifts: &open.lifts,
                pressed: match apps.press {
                    Some((Pressed::FolderCell(cell), _)) => Some(cell),
                    _ => None,
                },
                aimed: None,
                shake: apps.shake(),
                alpha,
            },
            None,
            |entry| apps.wanted(entry),
        );
        layers.push(Layer::Sprites(
            (sprites.into_iter())
                .map(|sprite| sprite.clipped(Rectangle::new((left, top).into(), (width, height).into())))
                .collect(),
        ));
        if let Some(picture) = &open.picture {
            front.push(Overlay {
                fade: alpha,
                id: &apps.ids[4],
                rect: Rectangle::new(
                    (place.panel.loc.x, top.round() as i32 - FOLDER_NOTCH).into(),
                    (place.panel.size.w, FOLDER_NOTCH + height.round() as i32).into(),
                ),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        if let Some(picture) = open.bottom.as_ref().filter(|_| height >= f64::from(FOLDER_SHADE)) {
            front.push(Overlay {
                fade: alpha,
                id: &apps.ids[7],
                rect: Rectangle::new(
                    (place.panel.loc.x, (top + height).round() as i32 - FOLDER_SHADE).into(),
                    picture.size,
                ),
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
    }

    /// The grid's icons, flying in and out, parted and dimmed for an open folder as far as
    /// `folder` says, and the pages' dots under them.
    pub(super) fn apps_pages<'a>(
        &'a self,
        apps: &'a AppGrid,
        layout: &Layout,
        area: Rectangle<i32, Logical>,
        folder: Option<(&FolderPlace, f64)>,
        leaving: Option<f64>,
        fade: f32,
    ) -> (Vec<Placed<'a>>, Option<Overlay<'a>>) {
        let (stock, animated) = (&self.app_stock, self.config.animations);
        let seen = (f64::from(area.loc.x), f64::from(area.loc.x + area.size.w));
        let folder_fade = folder.map_or(0.0, |(_, out)| out as f32);
        let aimed = match apps.target {
            // Among the places shown, the room kept before it counts too.
            Target::Onto(at) => Some(match apps.gap {
                Some(gap) if at >= gap => at + 1,
                _ => at,
            }),
            _ => None,
        };
        let dimmed = 1.0 - (1.0 - FOLDER_DIM) * folder_fade;
        // The rows down to the open folder's go up for its strip and the rest down,
        // dim, all but the folder itself.
        let parted = folder.map(|(place, out)| {
            let (up, down) = (f64::from(place.up) * out, f64::from(place.down()) * out);
            // A row that would go up past the search field's top goes out of sight.
            let past = f64::from(layout.search.loc.y + place.up + ICON_TOP + ICON / 2);
            // So does one that would go down past the floor, behind the Dock.
            let sunk = f64::from(layout.floor - place.down() - (NAME_END - ICON_TOP - ICON / 2));
            (f64::from(place.split()), up, down, place.notch.map(f64::from), (past, sunk))
        });
        let gone = (1.0 - folder_fade * 2.0).max(0.0);
        // Each in from off the screen, the middle ones of the pages first, and out the
        // other way. On a screen much larger than the grid, from two places around
        // it: from the screen's edges they would cross most of it.
        let around = Rectangle::new(
            layout.grid.loc - Point::from((layout.pitch.w * 2, layout.pitch.h * 2)),
            layout.grid.size + Size::from((layout.pitch.w * 4, layout.pitch.h * 4)),
        );
        let from = around.intersection(area).unwrap_or(area).to_f64();
        let (opened, half) = (apps.opened, layout.grid.size.to_f64() / 2.0);
        let middle = layout.grid.loc.to_f64() + Point::from((half.w, half.h));
        let reach = half.w.hypot(half.h).max(1.0);
        let flight = |home: Point<f64, Logical>| {
            let from_middle = home - middle;
            let arrived = if animated {
                crate::motion::app_arrival(opened, leaving, from_middle.x.hypot(from_middle.y) / reach)
            } else {
                1.0
            };
            let (now, grown) = crate::motion::app_flight(home, f64::from(CELL_WIDTH), from, arrived);
            // Solid as they come in, which fading in would show as icons still loading;
            // faded as they leave, not to be left where the view goes.
            let shown = if leaving.is_some() { (arrived * 3.0).clamp(0.0, 1.0) as f32 } else { 1.0 };
            match parted {
                Some((split, up, _, notch, (past, _))) if home.y < split => {
                    let open = notch.is_some_and(|notch| (home.x - notch).abs() < 1.0)
                        && split - home.y < f64::from(CELL_HEIGHT);
                    let shown = if home.y < past { shown * gone } else { shown };
                    (now - Point::from((0.0, up)), grown, if open { shown } else { shown * dimmed })
                }
                Some((_, _, down, _, (_, sunk))) => {
                    let shown = if home.y > sunk { shown * gone } else { shown };
                    (now + Point::from((0.0, down)), grown, shown * dimmed)
                }
                None => (now, grown, shown),
            }
        };
        let sprites = stock.board(
            &Board {
                origin: apps.pages_origin(layout),
                pitch: layout.pitch,
                seen,
                cells: &apps.cells,
                glides: &apps.glides,
                lifts: &apps.lifts,
                pressed: match apps.press {
                    Some((Pressed::Cell(cell), _)) => Some(cell),
                    _ => None,
                },
                aimed,
                shake: apps.shake(),
                // Flying in, they come in solid rather than with the view's fade.
                alpha: if animated && leaving.is_none() { 1.0 } else { fade },
            },
            Some(&flight),
            |entry| apps.wanted(entry),
        );
        let dots = apps.dots.as_ref().map(|(_, picture)| Overlay {
            fade,
            id: &apps.ids[1],
            rect: Rectangle::new(
                layout.grid.loc + Point::from((0, layout.grid.size.h)),
                picture.size,
            ),
            glass: None,
            // Gone before the rows under the folder come down over them.
            alpha: 1.0 - (folder_fade * 3.0).min(1.0),
            picture,
        });
        (sprites, dots)
    }

    /// The search field, let down from above the screen as the view comes in, and the
    /// candidates of what is being typed in it under it.
    pub(super) fn apps_search_overlays<'a>(
        &self,
        apps: &'a AppGrid,
        layout: &Layout,
        area: Rectangle<i32, Logical>,
        search_fade: f32,
        leaving: Option<f64>,
        front: &mut Vec<Overlay<'a>>,
    ) {
        if let Some((_, picture)) = &apps.search {
            // Let down from above the screen, and back up as the view leaves.
            let above = if self.config.animations {
                let way = f64::from(layout.search.loc.y + layout.search.size.h - area.loc.y);
                (way * (1.0 - crate::motion::apps_drop(apps.opened, leaving))).round() as i32
            } else {
                0
            };
            front.push(Overlay {
                // Its glass goes with it, out of the way of the rows.
                fade: search_fade,
                id: &apps.ids[2],
                rect: Rectangle::new(layout.search.loc - Point::from((0, above)), layout.search.size),
                glass: Some((Tier::Menu, SEARCH_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
        // shortcut: under the search field even while a folder is renamed, near enough there.
        if let Some((_, picture)) = &apps.candidates_picture {
            front.push(Overlay {
                fade: leaving.map_or(1.0, |leaving| leaving as f32),
                id: &apps.ids[6],
                rect: Rectangle::new(
                    (
                        layout.search.loc.x,
                        layout.search.loc.y + layout.search.size.h + 8,
                    )
                        .into(),
                    picture.size,
                ),
                glass: Some((Tier::Menu, CANDIDATES_RADIUS)),
                alpha: 1.0,
                picture,
            });
        }
    }

    /// How many times its size the overlay named `id` is drawn, about its middle: the
    /// applications on their way in or out, which come in from a little larger and leave
    /// the same way.
    pub fn apps_zoom_of(&self, id: &Id) -> Option<f64> {
        let overview = self.overview.as_ref()?;
        let apps = overview.apps.as_ref()?;
        // All of the view but its backdrop is as large as the view is shown; the search
        // field and the input method's candidates half as much larger.
        if !apps.ids.contains(id) || &apps.ids[3] == id {
            return None;
        }
        let whole = apps.layout.map_or(1.0, |layout| layout.zoom);
        let whole = if &apps.ids[2] == id || &apps.ids[6] == id { field_zoom(whole) } else { whole };
        let arriving = if &apps.ids[1] == id && self.config.animations {
            crate::motion::apps_zoom(apps.opened, overview.leaving())
        } else {
            1.0
        };
        Some(whole * arriving).filter(|zoom| (zoom - 1.0).abs() > ZOOM_AT_REST)
    }

    /// How many times its size the view is shown, or will be when it is: its sprites are
    /// drawn for that before it is.
    pub(super) fn apps_zoom(&self) -> f64 {
        let style = self.apps_style().unwrap_or(self.config.apps_view);
        self.layout_of(style).map_or(1.0, |layout| layout.zoom)
    }

    /// Where a point of the screen is in the view, before it is enlarged.
    pub(super) fn apps_within(&self, on_screen: Point<f64, Logical>) -> Point<f64, Logical> {
        let layout = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()?.layout);
        layout.map_or(on_screen, |layout| layout.within(on_screen))
    }
}
