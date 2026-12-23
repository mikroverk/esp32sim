//! A panel mounted turned (`--display-rotate`): the quarter turn between the panel's frame and the view a person sees.

/// Degrees the view is turned clockwise from the panel's own frame, as the page's `?rotate=`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation { R0, R90, R180, R270 }

impl std::str::FromStr for Rotation {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s { "0" => Ok(Self::R0), "90" => Ok(Self::R90), "180" => Ok(Self::R180), "270" => Ok(Self::R270), _ => Err(format!("{s:?}: expected 0, 90, 180 or 270")) }
    }
}

impl Rotation {
    pub fn degrees(self) -> u32 { self as u32 * 90 }

    /// The point of a `width`×`height` panel under (x, y) of its view: `panelPoint` of the page
    /// (`web/touch-input.js`), which is given the view's size instead. A point beyond the view's edge
    /// counts as on it, as the page's pointer does; without a turn a point is passed on as it is.
    pub fn panel_point(self, x: u16, y: u16, width: u32, height: u32) -> (u16, u16) {
        let last = |n: u32| n.saturating_sub(1).min(u16::MAX.into()) as u16;
        let (right, bottom) = (last(width), last(height));
        match self {
            Self::R0 => (x, y),
            Self::R90 => (y.min(right), bottom - x.min(bottom)),
            Self::R180 => (right - x.min(right), bottom - y.min(bottom)),
            Self::R270 => (right - y.min(right), x.min(bottom)),
        }
    }

    /// The view of a panel's frame, with its width and height.
    pub fn view(self, width: u32, height: u32, px: Vec<u16>) -> (u32, u32, Vec<u16>) {
        let (w, h) = match self { Self::R0 => return (width, height, px), Self::R180 => (width, height), Self::R90 | Self::R270 => (height, width) };
        let at = |x: u32, y: u32| { let (x, y) = self.panel_point(x as u16, y as u16, width, height); px[y as usize * width as usize + x as usize] };
        let turned = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect();
        (w, h, turned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ALL: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];

    #[test]
    fn only_the_four_quarter_turns_parse() {
        for (text, rotation) in ["0", "90", "180", "270"].into_iter().zip(ALL) {
            assert_eq!(text.parse(), Ok(rotation));
            assert_eq!(rotation.degrees().to_string(), text);
        }
        for bad in ["", "45", "360", "-90", "+90", "090", "90.0", " 90", "cw"] {
            assert_eq!(bad.parse::<Rotation>(), Err(format!("{bad:?}: expected 0, 90, 180 or 270")));
        }
    }

    /// The four corners of the view of a 368×448 panel, clockwise from the top left, and the panel's
    /// point under each. `tools/touch-input-test.mjs` holds the page's `panelPoint` to the same panel.
    #[test]
    fn each_corner_of_the_view_is_the_corner_of_the_panel_turned_there() {
        let (top_left, top_right, bottom_right, bottom_left) = ((0, 0), (367, 0), (367, 447), (0, 447));
        for (rotation, (right, bottom), corners) in [
            (Rotation::R0, (367, 447), [top_left, top_right, bottom_right, bottom_left]),
            (Rotation::R90, (447, 367), [bottom_left, top_left, top_right, bottom_right]),
            (Rotation::R180, (367, 447), [bottom_right, bottom_left, top_left, top_right]),
            (Rotation::R270, (447, 367), [top_right, bottom_right, bottom_left, top_left]),
        ] {
            let view = [(0, 0), (right, 0), (right, bottom), (0, bottom)];
            assert_eq!(view.map(|(x, y)| rotation.panel_point(x, y, 368, 448)), corners, "{rotation:?}");
        }
    }

    #[test]
    fn a_point_beyond_the_view_is_on_its_edge_and_an_empty_panel_has_only_the_origin() {
        assert_eq!(Rotation::R0.panel_point(9000, 9001, 368, 448), (9000, 9001), "no turn: the board sees what the script said");
        assert_eq!(Rotation::R90.panel_point(448, 368, 368, 448), (367, 0));
        assert_eq!(Rotation::R180.panel_point(368, 448, 368, 448), (0, 0));
        assert_eq!(Rotation::R270.panel_point(448, 368, 368, 448), (0, 447));
        for rotation in ALL { assert_eq!(rotation.panel_point(0, 0, 0, 0), (0, 0)); }
    }

    #[test]
    fn a_view_is_the_frame_turned_clockwise() {
        // 1 2 3
        // 4 5 6
        let frame = vec![1, 2, 3, 4, 5, 6];
        for (rotation, view) in [
            (Rotation::R0, (3, 2, vec![1, 2, 3, 4, 5, 6])),
            (Rotation::R90, (2, 3, vec![4, 1, 5, 2, 6, 3])),
            (Rotation::R180, (3, 2, vec![6, 5, 4, 3, 2, 1])),
            (Rotation::R270, (2, 3, vec![3, 6, 2, 5, 1, 4])),
        ] {
            assert_eq!(rotation.view(3, 2, frame.clone()), view, "{rotation:?}");
            assert_eq!(rotation.view(0, 0, Vec::new()), (0, 0, Vec::new()));
        }
    }
}
