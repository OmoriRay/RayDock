use tauri::image::Image;

#[derive(Clone, Copy)]
pub enum Icon {
    Edit,
    MoreActions,
    PanelControl,
    Add,
    Play,
    Folder,
    Shield,
    Trash,
    Divider,
    Refresh,
    Gear,
    Shirt,
    Power,
}

type Color = [u8; 3];
const BLUE: Color = [57, 135, 201];
const GOLD: Color = [243, 181, 64];
const TEAL: Color = [36, 165, 149];
const RED: Color = [216, 95, 103];

impl Icon {
    // Average covered samples in straight-alpha RGBA, preserving color on translucent edges.
    pub fn image(self) -> Image<'static> {
        let mut pixels = Vec::with_capacity(16 * 16 * 4);
        for y in 0..16 {
            for x in 0..16 {
                let mut sum = [0u16; 3];
                let mut count = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        if let Some(rgb) = self.sample(
                            x as f32 + (sx as f32 + 0.5) / 4.,
                            y as f32 + (sy as f32 + 0.5) / 4.,
                        ) {
                            for (total, value) in sum.iter_mut().zip(rgb) {
                                *total += u16::from(value);
                            }
                            count += 1;
                        }
                    }
                }
                pixels.extend(sum.map(|c| (c / count.max(1)) as u8));
                pixels.push(((count * 255 + 8) / 16) as u8);
            }
        }
        Image::new_owned(pixels, 16, 16)
    }

    fn sample(self, x: f32, y: f32) -> Option<Color> {
        let rect = |left, top, right, bottom| x >= left && x < right && y >= top && y < bottom;
        let dx = x - 8.;
        let dy = y - 8.;
        let radius = dx.hypot(dy);
        let shape = match self {
            Self::Edit => {
                let along = x - y;
                let across = (x + y - 16.).abs();
                if across > 2.6 || !(-11.5..9.5).contains(&along) || across > (along + 11.5) * 0.6 {
                    return None;
                }
                return Some(if along < -7. {
                    [110, 99, 90]
                } else if along > 6. {
                    RED
                } else {
                    GOLD
                });
            }
            Self::MoreActions => {
                let tile_x = ((dx.abs() - 3.5).abs() - 1.25).max(0.);
                let tile_y = ((dy.abs() - 3.5).abs() - 1.25).max(0.);
                (tile_x.hypot(tile_y) <= 1.25, [107, 128, 202])
            }
            Self::PanelControl => {
                let frame = rect(1., 2., 15., 12.) && !rect(3., 4., 13., 10.);
                let stand = rect(7., 12., 9., 13.) || rect(4., 13., 12., 14.5);
                (frame || stand, TEAL)
            }
            Self::Add => (rect(6.6, 2., 9.4, 14.) || rect(2., 6.6, 14., 9.4), TEAL),
            Self::Play => (x >= 4. && x < 14. - dy.abs() * 1.65, [70, 167, 106]),
            Self::Folder => {
                if rect(1., 5., 15., 13.5) {
                    return Some(GOLD);
                }
                (
                    rect(1., 2.8, 7., 6.) || rect(5., 4., 14., 6.),
                    [191, 131, 51],
                )
            }
            Self::Shield => {
                let edge = if y < 8. { 6. } else { 6. * (15. - y) / 7. };
                (
                    y >= 1.2 + dx.abs() * 0.25 && dx.abs() <= edge,
                    if (x < 8.) == (y < 8.) { BLUE } else { GOLD },
                )
            }
            Self::Trash => {
                let bin = rect(3.7, 6., 12.3, 14.)
                    && !(y < 12. && y > 7.5 && ((x - 6.5).abs() < 0.55 || (x - 9.5).abs() < 0.55));
                (
                    bin || rect(2.4, 3.4, 13.6, 5.2) || rect(6., 1.6, 10., 4.),
                    RED,
                )
            }
            Self::Divider => (rect(7., 1.5, 9., 14.5), [123, 144, 164]),
            Self::Refresh => {
                let arc = (3.8..6.).contains(&radius) && !(dx > 0. && dy > -1. && dy < 2.8);
                let arrow = rect(8., 2., 14.5, 7.5) && y > 7.5 - (x - 8.);
                (arc || arrow, TEAL)
            }
            Self::Gear => {
                let tooth = (dy.atan2(dx) * 8.).cos() > 0.15;
                (
                    radius > 2.5 && (radius < 5.1 || tooth && radius < 6.8),
                    [113, 140, 168],
                )
            }
            Self::Shirt => {
                let sleeves = (2.5..8.).contains(&y) && dx.abs() < 5. + (y - 2.5) * 0.55;
                (
                    (sleeves || rect(4., 6., 12., 14.)) && (y - 2.).hypot(dx) > 2.2,
                    [155, 113, 199],
                )
            }
            Self::Power => (
                (4.1..6.3).contains(&radius) && !(dy < 0. && dx.abs() < 2.5)
                    || rect(7., 1., 9., 8.),
                RED,
            ),
        };
        shape.0.then_some(shape.1)
    }
}
