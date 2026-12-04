//! Waterfall colour maps, as 1024-entry lookup tables (sRGB, 0–1).

// The polynomial fits are published to this precision; keep them as written.
#![allow(clippy::excessive_precision)]

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Colormap {
    SubFloor,
    Theme,
    Turbo,
    Viridis,
    Magma,
    Inferno,
    Grey,
}

impl Colormap {
    pub const ALL: [Colormap; 7] = [Self::SubFloor, Self::Theme, Self::Turbo, Self::Viridis, Self::Magma, Self::Inferno, Self::Grey];

    pub fn label(self) -> &'static str {
        match self {
            Self::SubFloor => "SUBFLOOR",
            Self::Theme => "THEME",
            Self::Turbo => "TURBO",
            Self::Viridis => "VIRIDIS",
            Self::Magma => "MAGMA",
            Self::Inferno => "INFERNO",
            Self::Grey => "GREY",
        }
    }

    /// The table. `theme` gives the stops for `Theme`: background, then colours rising in energy.
    pub fn lut(self, theme: Option<&[[f32; 3]]>) -> [[f32; 4]; 1024] {
        let mut out = [[0.0f32; 4]; 1024];
        for (i, o) in out.iter_mut().enumerate() {
            let x = i as f32 / 1023.0;
            let c = self.at(x, theme);
            *o = [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0), 1.0];
        }
        out
    }

    pub fn at(self, x: f32, theme: Option<&[[f32; 3]]>) -> [f32; 3] {
        match self {
            Self::SubFloor => stops(
                x,
                &[
                    (0.00, hex(0x04060f)),
                    (0.16, hex(0x0a1f4f)),
                    (0.34, hex(0x10509f)),
                    (0.50, hex(0x1e9ad6)),
                    (0.63, hex(0x5fe0e8)),
                    (0.75, hex(0xffe066)),
                    (0.87, hex(0xff7b2e)),
                    (0.95, hex(0xff3048)),
                    (1.00, hex(0xfff4f0)),
                ],
            ),
            Self::Theme => {
                let fallback = [hex(0x04060f), hex(0x1e9ad6), hex(0xffe066), hex(0xff3048), hex(0xffffff)];
                let colours: Vec<[f32; 3]> = theme.map(|t| t.to_vec()).unwrap_or_else(|| fallback.to_vec());
                let n = colours.len().max(2);
                let pts: Vec<(f32, [f32; 3])> = colours
                    .iter()
                    .enumerate()
                    // The background holds the bottom fifth, so the noise floor stays dark.
                    .map(|(i, &c)| (if i == 0 { 0.0 } else { 0.2 + 0.8 * (i - 1) as f32 / (n - 2).max(1) as f32 }, c))
                    .collect();
                stops(x, &pts)
            }
            Self::Turbo => {
                let r = 0.13572138 + x * (4.6153926 + x * (-42.66032258 + x * (132.13108234 + x * (-152.94239396 + x * 59.28637943))));
                let g = 0.09140261 + x * (2.19418839 + x * (4.84296658 + x * (-14.18503333 + x * (4.27729857 + x * 2.82956604))));
                let b = 0.1066733 + x * (12.64194608 + x * (-60.58204836 + x * (110.36276771 + x * (-89.90310912 + x * 27.34824973))));
                [r, g, b]
            }
            Self::Viridis => poly6(
                x,
                [
                    [0.277_727_3, 0.005_407_345, 0.334_099_8],
                    [0.105_093_04, 1.404_613_5, 1.384_590_2],
                    [-0.330_861_83, 0.214_847_56, 0.095_095_16],
                    [-4.634_230_5, -5.799_101, -19.332_441],
                    [6.228_27, 14.179_933, 56.690_553],
                    [4.776_385, -13.745_145, -65.353_035],
                    [-5.435_456, 4.645_852_6, 26.312_435],
                ],
            ),
            Self::Magma => poly6(
                x,
                [
                    [-0.002_136_485, -0.000_749_655, -0.005_386_128],
                    [0.251_660_54, 0.677_523_24, 2.494_026_6],
                    [8.353_717, -3.577_719_5, 0.314_467_9],
                    [-27.668_733, 14.264_731, -13.649_213],
                    [52.176_14, -27.943_605, 12.944_169],
                    [-50.768_524, 29.046_583, 4.234_153],
                    [18.655_705, -11.489_773, -5.601_961_5],
                ],
            ),
            Self::Inferno => poly6(
                x,
                [
                    [0.000_218_940_37, 0.001_651_004_6, -0.019_480_898],
                    [0.106_513_42, 0.563_956_44, 3.932_712_3],
                    [11.602_493, -3.972_854, -15.942_394],
                    [-41.703_995, 17.436_399, 44.354_145],
                    [77.162_94, -33.402_36, -81.807_32],
                    [-71.319_43, 32.626_064, 73.209_52],
                    [25.131_126, -12.242_669, -23.070_325],
                ],
            ),
            Self::Grey => [x, x, x],
        }
    }
}

pub fn hex(v: u32) -> [f32; 3] {
    [((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0]
}

fn stops(x: f32, pts: &[(f32, [f32; 3])]) -> [f32; 3] {
    if x <= pts[0].0 {
        return pts[0].1;
    }
    for w in pts.windows(2) {
        let (x0, c0) = w[0];
        let (x1, c1) = w[1];
        if x <= x1 {
            let t = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            // Smoothstep between stops: no visible kinks in the gradient.
            let t = t * t * (3.0 - 2.0 * t);
            return [c0[0] + (c1[0] - c0[0]) * t, c0[1] + (c1[1] - c0[1]) * t, c0[2] + (c1[2] - c0[2]) * t];
        }
    }
    pts[pts.len() - 1].1
}

fn poly6(x: f32, c: [[f32; 3]; 7]) -> [f32; 3] {
    let mut out = [0.0; 3];
    for k in 0..3 {
        out[k] = c[0][k] + x * (c[1][k] + x * (c[2][k] + x * (c[3][k] + x * (c[4][k] + x * (c[5][k] + x * c[6][k])))));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_run_dark_to_bright() {
        for map in Colormap::ALL {
            let lum = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let lut = map.lut(None);
            let lo = lum([lut[0][0], lut[0][1], lut[0][2]]);
            let hi = lut.iter().map(|c| lum([c[0], c[1], c[2]])).fold(0.0f32, f32::max);
            assert!(lo < 0.15, "{map:?} starts too bright ({lo})");
            assert!(hi > lo + 0.3, "{map:?} does not brighten ({lo} → {hi})");
        }
    }
}
