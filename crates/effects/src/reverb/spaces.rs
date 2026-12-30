//! What makes the six spaces of the Reverb different: a table of numbers, and what becomes of it
//! at a size and a sample rate.
//!
//! The layouts were chosen by measurement, out of 100 for each space (300 for Bloom): even bass,
//! little ringing, and a source on one side that is not heard on the other one first.

use super::LINES;
use super::tank::WIDEST;
use crate::cells::CELL;
use std::array::from_fn;

/// Times are milliseconds at Size 100 %.
pub(super) struct Space {
    /// The shortest and the longest line. The others lie between them in equal ratios.
    pub lines: [f64; 2],
    /// Delays of the three stages of the diffusion.
    pub stages: [[f64; LINES]; 3],
    /// Share of the diffusion in the first sound. The reflections have the rest of the energy.
    pub wash: f32,
    /// When the first sound arrives on average.
    pub arrives: f64,
    /// Decay below the low corner, times Decay.
    pub low: f64,
    /// Decay above the high corner at Damping 40 and at 100, times Decay.
    pub high: [f64; 2],
    /// Highs arrive before the lows, as on a sheet of steel.
    chirp: bool,
    pub reflections: Option<&'static Reflections>,
}

/// [to left, to right][from left, from right][(time after the direct sound, gain)]. The energy
/// that arrives at each ear is 1.
type Reflections = [[[(f64, f32); TAPS]; 2]; 2];
pub(super) const TAPS: usize = 12;

/// The signs are the same in every space, so a change of the space cannot flip one.
pub(super) const STAGE_SIGNS: [[f32; LINES]; 3] = [
    [
        -1., -1., -1., -1., 1., 1., -1., 1., -1., 1., -1., -1., -1., 1., -1., -1.,
    ],
    [
        -1., 1., -1., 1., -1., -1., -1., 1., 1., -1., 1., -1., -1., 1., -1., 1.,
    ],
    [
        1., -1., 1., -1., 1., 1., 1., -1., -1., 1., -1., 1., -1., 1., 1., 1.,
    ],
];
pub(super) const OUTPUT_SIGNS: [f32; LINES] = [
    -1., 1., 1., 1., -1., 1., 1., 1., 1., 1., 1., 1., 1., 1., -1., 1.,
];

/// In the order of Type: the three old ones, then the new ones.
pub(super) static SPACES: [Space; 6] = [
    // Room
    Space {
        lines: [12.0, 45.0],
        stages: [
            [
                2.5208, 2.8333, 2.1667, 0.6458, 2.3542, 0.5417, 2.7500, 1.4792, 0.1667, 2.0417,
                0.7917, 1.6458, 1.1042, 0.3333, 1.1875, 1.6875,
            ],
            [
                3.9792, 4.1667, 0.0417, 1.3333, 5.6458, 2.9167, 5.4167, 4.9375, 1.5000, 3.6042,
                0.9583, 3.2708, 2.0000, 4.6875, 0.6667, 2.2500,
            ],
            [
                4.4375, 10.0000, 10.5208, 4.8958, 6.5625, 2.8333, 8.2083, 3.2917, 8.8958, 7.1875,
                0.6042, 11.3750, 5.8958, 1.7917, 1.1875, 9.0000,
            ],
        ],
        wash: 0.00,
        arrives: 9.53,
        low: 1.00,
        high: [0.60, 0.06],
        chirp: false,
        reflections: Some(&ROOM),
    },
    // Hall
    Space {
        lines: [40.0, 130.0],
        stages: [
            [
                5.6667, 1.2500, 0.3958, 8.1667, 3.8542, 8.7500, 2.9167, 7.2708, 5.4167, 1.9167,
                7.5000, 1.1042, 6.2917, 4.1042, 2.7708, 4.9792,
            ],
            [
                12.5417, 4.9167, 10.3125, 15.0208, 2.3542, 17.7083, 8.6875, 6.3542, 9.4583, 1.6458,
                13.8750, 11.3333, 3.6875, 1.0833, 7.0000, 16.0833,
            ],
            [
                23.9167, 5.1458, 10.1250, 18.2083, 14.0625, 17.7917, 13.2292, 1.9375, 26.8333,
                8.8750, 28.4583, 33.2292, 30.2292, 35.3958, 21.9792, 3.5625,
            ],
        ],
        wash: 0.50,
        arrives: 33.19,
        low: 1.20,
        high: [0.50, 0.15],
        chirp: false,
        reflections: Some(&HALL),
    },
    // Plate
    Space {
        lines: [22.0, 70.0],
        stages: [
            [
                0.4167, 0.0208, 2.2083, 1.2083, 1.6458, 1.2500, 2.6875, 3.1250, 3.9375, 4.7083,
                4.2083, 3.6250, 3.0208, 2.0833, 4.4792, 0.8125,
            ],
            [
                4.7708, 5.9167, 2.3125, 9.7917, 0.5625, 4.2708, 5.0000, 7.9375, 8.6042, 1.7500,
                6.4167, 0.7083, 3.3125, 7.0000, 9.2708, 3.0417,
            ],
            [
                10.1875, 18.3333, 4.7083, 7.5625, 2.8125, 0.1458, 5.0625, 2.0000, 16.3750, 9.8125,
                13.5208, 15.2292, 14.9167, 11.7708, 19.7292, 7.0833,
            ],
        ],
        wash: 0.60,
        arrives: 17.5,
        low: 1.10,
        high: [0.65, 0.25],
        chirp: true,
        reflections: None,
    },
    // Chamber
    Space {
        lines: [18.0, 60.0],
        stages: [
            [
                0.0208, 0.3750, 1.2083, 1.6458, 2.6250, 3.8333, 1.2917, 3.3542, 3.5833, 2.1875,
                3.2292, 0.9375, 2.3958, 2.9375, 0.5833, 1.9375,
            ],
            [
                4.7292, 5.7292, 1.9583, 3.8958, 0.2083, 3.3333, 7.3125, 2.9792, 6.4167, 7.9583,
                5.0625, 1.3958, 2.1458, 0.8750, 4.1875, 6.5417,
            ],
            [
                15.3542, 12.9792, 4.1042, 13.1042, 9.8542, 3.5208, 6.3125, 2.5417, 7.3125, 11.3958,
                14.2708, 1.7917, 10.2708, 0.5000, 8.3542, 5.4375,
            ],
        ],
        wash: 0.00,
        arrives: 10.24,
        low: 0.85,
        high: [0.70, 0.12],
        chirp: false,
        reflections: Some(&CHAMBER),
    },
    // Bloom
    Space {
        lines: [50.0, 150.0],
        stages: [
            [
                19.2708, 27.6042, 16.1042, 4.3542, 36.9375, 11.6667, 24.5417, 8.6667, 13.3958,
                22.0833, 0.3750, 33.6250, 5.4375, 38.2500, 32.3958, 25.3958,
            ],
            [
                15.7083, 46.7292, 44.4583, 71.8125, 24.1250, 7.5000, 31.5000, 54.6875, 69.1875,
                61.1458, 75.9167, 11.3125, 0.6875, 37.8125, 59.1250, 27.7708,
            ],
            [
                150.3125, 17.2292, 138.4583, 116.0417, 76.8542, 48.7292, 26.9583, 102.2292,
                86.3750, 65.7708, 96.0208, 9.0208, 127.5000, 54.2500, 35.6875, 145.6667,
            ],
        ],
        wash: 1.00,
        arrives: 140.,
        low: 1.00,
        high: [0.40, 0.10],
        chirp: false,
        reflections: None,
    },
    // Foil
    Space {
        lines: [16.0, 58.0],
        stages: [
            [
                1.4375, 2.9583, 0.3542, 0.4167, 0.8542, 2.4375, 1.6250, 2.3333, 1.7083, 2.6250,
                0.6250, 0.9792, 2.1042, 1.9375, 1.1875, 0.0000,
            ],
            [
                5.7083, 1.2292, 0.7500, 0.6875, 4.8333, 1.5000, 2.2083, 3.5208, 2.7500, 3.9167,
                3.2500, 4.2292, 0.1250, 2.4167, 5.5208, 5.0833,
            ],
            [
                6.5625, 4.8542, 0.9375, 3.6667, 5.8125, 2.2083, 2.6667, 11.6042, 10.6875, 8.1667,
                0.4792, 10.1458, 7.1042, 8.2708, 3.7917, 9.4167,
            ],
        ],
        wash: 0.60,
        arrives: 10.5,
        low: 1.35,
        high: [0.25, 0.06],
        chirp: false,
        reflections: None,
    },
];

static ROOM: Reflections = [
    [
        [
            (3.2708, 0.4725),
            (8.7500, -0.3113),
            (8.7500, -0.2675),
            (9.3125, -0.2598),
            (10.6042, -0.2401),
            (11.1458, 0.2375),
            (14.5625, -0.1681),
            (14.8542, 0.1672),
            (15.3125, -0.1655),
            (15.3542, -0.1612),
            (15.4583, -0.1638),
            (16.1875, 0.1595),
        ],
        [
            (7.1875, 0.2487),
            (9.4792, -0.1826),
            (9.7083, 0.1792),
            (14.7083, 0.1218),
            (15.1667, -0.1192),
            (15.7500, 0.1355),
            (15.7917, -0.1346),
            (16.2083, 0.1140),
            (17.0417, 0.1278),
            (17.3750, -0.1063),
            (17.7708, -0.1261),
            (17.8542, 0.1235),
        ],
    ],
    [
        [
            (4.2708, 0.2607),
            (8.0000, -0.1998),
            (8.9792, -0.1569),
            (9.5833, -0.1526),
            (10.2083, -0.1501),
            (10.8333, -0.1441),
            (14.5417, 0.1038),
            (14.6667, -0.1192),
            (15.0625, 0.1003),
            (15.2917, 0.1158),
            (15.9792, -0.0943),
            (16.5833, 0.0935),
        ],
        [
            (3.2917, -0.4751),
            (6.7708, -0.3559),
            (8.8542, -0.2675),
            (10.3958, 0.2452),
            (12.0000, 0.2624),
            (13.7292, -0.1749),
            (15.7500, -0.1595),
            (16.1458, 0.1612),
            (17.0000, -0.1509),
            (17.4167, -0.1509),
            (17.5000, 0.1518),
            (17.6875, -0.1784),
        ],
    ],
];
static CHAMBER: Reflections = [
    [
        [
            (5.6458, 0.4039),
            (5.9583, -0.3987),
            (10.5000, -0.2504),
            (11.2708, 0.2384),
            (11.5000, 0.2375),
            (11.5417, 0.2332),
            (12.1458, 0.2281),
            (13.4792, 0.1818),
            (16.1875, -0.1595),
            (16.3958, 0.1561),
            (16.7083, 0.1586),
            (17.3125, -0.1526),
        ],
        [
            (6.2708, 0.2555),
            (9.3333, -0.1758),
            (10.4167, 0.1698),
            (12.3542, -0.1483),
            (14.5000, 0.1140),
            (14.7500, -0.1329),
            (14.7708, 0.1303),
            (15.5000, 0.1295),
            (15.5000, -0.1269),
            (15.9167, 0.1278),
            (16.8958, -0.1020),
            (17.5625, -0.1012),
        ],
    ],
    [
        [
            (6.2917, -0.2512),
            (9.3333, 0.1784),
            (12.8542, 0.1466),
            (13.3125, -0.1415),
            (13.3125, -0.1406),
            (13.7083, 0.1389),
            (14.0000, 0.1355),
            (15.0208, 0.1518),
            (15.6042, -0.1080),
            (15.6250, -0.1098),
            (16.6875, 0.1012),
            (17.2292, 0.1192),
        ],
        [
            (5.9375, -0.4193),
            (6.1250, -0.4142),
            (8.7083, 0.2890),
            (8.9583, -0.2804),
            (14.2292, -0.1809),
            (14.6042, 0.1741),
            (15.2083, -0.1706),
            (15.3958, 0.1681),
            (16.2500, -0.1655),
            (16.6250, 0.1638),
            (17.2292, 0.1586),
            (17.3125, -0.1604),
        ],
    ],
];
static HALL: Reflections = [
    [
        [
            (4.1250, -0.5642),
            (25.1458, 0.2855),
            (31.3542, -0.2581),
            (46.5208, -0.2015),
            (48.7917, 0.1964),
            (49.4583, -0.2332),
            (51.1667, -0.1912),
            (60.8125, 0.1732),
            (61.3333, 0.1449),
            (63.9792, 0.1389),
            (69.7500, 0.1321),
            (74.9375, 0.1055),
        ],
        [
            (34.1250, -0.2341),
            (46.5625, -0.1646),
            (51.1458, -0.1561),
            (52.9583, 0.1286),
            (57.6667, -0.1218),
            (59.6458, -0.1655),
            (60.8125, 0.1175),
            (61.3958, 0.1158),
            (62.4792, 0.1381),
            (65.0833, -0.1149),
            (67.9583, -0.1535),
            (69.9375, -0.1286),
        ],
    ],
    [
        [
            (23.9375, -0.2470),
            (26.9375, -0.2007),
            (30.7083, -0.2221),
            (50.9792, -0.1398),
            (54.3333, -0.1123),
            (60.7500, 0.1046),
            (62.8333, 0.1003),
            (64.5833, -0.1012),
            (64.9792, -0.1175),
            (68.0208, -0.0943),
            (69.2500, 0.1132),
            (75.3958, 0.1243),
        ],
        [
            (4.0208, 0.5642),
            (25.4375, 0.2864),
            (28.8542, -0.3164),
            (49.6250, 0.1929),
            (53.2500, 0.1586),
            (56.0417, -0.2161),
            (64.9375, 0.1638),
            (66.9792, -0.1372),
            (67.9792, -0.1329),
            (68.4792, 0.1321),
            (69.4375, -0.1526),
            (76.4167, -0.1475),
        ],
    ],
];

/// All that belongs to a space at one size, in samples. It changes as a whole: the old and the
/// new one are read side by side for a moment.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub pre_delay: usize,
    pub stages: [[usize; LINES]; 3],
    pub lines: [usize; LINES],
    /// [to left, to right][from left, from right]
    pub taps: [[[usize; TAPS]; 2]; 2],
    pub gains: [[[f32; TAPS]; 2]; 2],
    pub has_reflections: bool,
    pub wash: f32,
    pub has_chirp: bool,
}

impl Space {
    /// The lengths of the lines in samples. They feed back, so each has room for a cell and for
    /// the way that Modulation moves it.
    pub fn lines(&self, size: f64, rate: f64) -> [usize; LINES] {
        let least = CELL + 4 + (WIDEST * rate).ceil() as usize;
        let [shortest, longest] = self.lines;
        from_fn(|i| {
            let ms = shortest * (longest / shortest).powf(i as f64 / (LINES - 1) as f64);
            ((ms * size * rate / 1000.).round() as usize).max(least)
        })
    }

    pub fn shape(&self, size: f64, pre_delay: usize, rate: f64) -> Shape {
        let samples = |ms: f64| (ms * size * rate / 1000.).round() as usize;
        let share = self.share();
        let taps = |to: usize, from: usize, i: usize| {
            self.reflections.map_or((0., 0.), |it| it[to][from][i])
        };
        Shape {
            pre_delay,
            stages: self.stages.map(|stage| stage.map(samples)),
            lines: self.lines(size, rate),
            taps: from_fn(|to| from_fn(|from| from_fn(|i| samples(taps(to, from, i).0)))),
            gains: from_fn(|to| from_fn(|from| from_fn(|i| share * taps(to, from, i).1))),
            has_reflections: self.reflections.is_some(),
            wash: self.wash,
            has_chirp: self.chirp,
        }
    }

    /// The gain of the reflections: the rest of an energy that is 1 with the wash.
    pub fn share(&self) -> f32 {
        (1. - self.wash * self.wash).sqrt()
    }

    /// The energy of the first sound before Distance.
    pub fn first_energy(&self) -> f64 {
        match self.reflections {
            Some(_) => 1.,
            None => f64::from(self.wash).powi(2),
        }
    }
}
