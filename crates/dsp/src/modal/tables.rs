pub const MAX_MODES: usize = 9;

pub const BEAM_ROOTS: [f64; 8] = [
    4.730_040_744_862_704,
    7.853_204_624_095_838,
    10.995_607_838_001_671,
    14.137_165_491_257_463,
    17.278_759_657_399_483,
    20.420_352_245_626_063,
    23.561_944_902_040_45,
    26.703_537_555_508_184,
];

pub const CANTILEVER_ROOTS: [f64; 4] = [
    1.875_104_068_711_961_1,
    4.694_091_132_974_174,
    7.854_757_438_237_612,
    10.995_540_734_875_465,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Model {
    UniformBar,
    #[default]
    Marimba,
    Vibraphone,
    TubularBell,
    ChurchBell,
    Glass,
}

impl Model {
    pub const ALL: [Self; 6] = [
        Self::UniformBar,
        Self::Marimba,
        Self::Vibraphone,
        Self::TubularBell,
        Self::ChurchBell,
        Self::Glass,
    ];

    pub fn from_index(index: usize) -> Self {
        Self::ALL[index.min(Self::ALL.len() - 1)]
    }

    pub fn modes(self) -> &'static [TableMode] {
        match self {
            Self::UniformBar => &UNIFORM_BAR,
            Self::Marimba => &MARIMBA,
            Self::Vibraphone => &VIBRAPHONE,
            Self::TubularBell => &TUBULAR_BELL,
            Self::ChurchBell => &CHURCH_BELL,
            Self::Glass => &GLASS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ratio {
    Beam(usize),
    Cantilever(usize),
    Chime(usize),
    Ring(u32),
    Fixed(f64),
}

impl Ratio {
    pub fn value(self) -> f64 {
        match self {
            Self::Beam(index) => (BEAM_ROOTS[index] / BEAM_ROOTS[0]).powi(2),
            Self::Cantilever(index) => (CANTILEVER_ROOTS[index] / CANTILEVER_ROOTS[0]).powi(2),
            Self::Chime(index) => 2.0 * (BEAM_ROOTS[index] / BEAM_ROOTS[3]).powi(2),
            Self::Ring(order) => ring(order) / ring(2),
            Self::Fixed(ratio) => ratio,
        }
    }
}

fn ring(order: u32) -> f64 {
    let n = f64::from(order);
    n * (n * n - 1.0) / (n * n + 1.0).sqrt()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Beam(usize),
    Uniform,
}

impl Shape {
    pub fn weight(self, position: f64) -> f64 {
        match self {
            Self::Beam(index) => beam_shape(BEAM_ROOTS[index], position),
            Self::Uniform => 1.0,
        }
    }
}

pub fn beam_shape(root: f64, position: f64) -> f64 {
    let x = root * position;
    let sigma = (root.cosh() - root.cos()) / (root.sinh() - root.sin());
    0.5 * (x.cosh() + x.cos() - sigma * (x.sinh() + x.sin()))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TableMode {
    pub ratio: Ratio,
    pub gain: f64,
    pub decay: f64,
    pub shape: Shape,
}

const fn beam(index: usize, gain: f64, decay: f64) -> TableMode {
    TableMode {
        ratio: Ratio::Beam(index),
        gain,
        decay,
        shape: Shape::Beam(index),
    }
}

const fn tuned(ratio: f64, index: usize, gain: f64, decay: f64) -> TableMode {
    TableMode {
        ratio: Ratio::Fixed(ratio),
        gain,
        decay,
        shape: Shape::Beam(index),
    }
}

const fn chime(index: usize, gain: f64, decay: f64) -> TableMode {
    TableMode {
        ratio: Ratio::Chime(index),
        gain,
        decay,
        shape: Shape::Beam(index),
    }
}

const fn shell(ratio: f64, gain: f64, decay: f64) -> TableMode {
    TableMode {
        ratio: Ratio::Fixed(ratio),
        gain,
        decay,
        shape: Shape::Uniform,
    }
}

const fn ring_mode(order: u32, gain: f64, decay: f64) -> TableMode {
    TableMode {
        ratio: Ratio::Ring(order),
        gain,
        decay,
        shape: Shape::Uniform,
    }
}

const UNIFORM_BAR: [TableMode; 6] = [
    beam(0, 1.0, 1.0),
    beam(1, 0.55, 0.6),
    beam(2, 0.35, 0.4),
    beam(3, 0.25, 0.3),
    beam(4, 0.18, 0.22),
    beam(5, 0.12, 0.16),
];

const MARIMBA: [TableMode; 3] = [
    tuned(1.0, 0, 1.0, 1.0),
    tuned(4.0, 1, 0.3, 0.4),
    tuned(9.2, 2, 0.12, 0.2),
];

const VIBRAPHONE: [TableMode; 3] = [
    tuned(1.0, 0, 1.0, 1.0),
    tuned(4.0, 1, 0.4, 0.5),
    tuned(10.0, 2, 0.15, 0.3),
];

const TUBULAR_BELL: [TableMode; 8] = [
    chime(0, 0.05, 1.0),
    chime(1, 0.1, 1.0),
    chime(2, 0.25, 0.9),
    chime(3, 0.8, 0.8),
    chime(4, 1.0, 0.7),
    chime(5, 0.7, 0.6),
    chime(6, 0.4, 0.5),
    chime(7, 0.25, 0.4),
];

const CHURCH_BELL: [TableMode; 9] = [
    shell(0.5, 0.6, 1.0),
    shell(1.0, 0.7, 0.7),
    shell(1.2, 0.6, 0.6),
    shell(1.5, 0.3, 0.5),
    shell(2.0, 1.0, 0.45),
    shell(2.5, 0.35, 0.35),
    shell(2.667, 0.3, 0.3),
    shell(3.0, 0.3, 0.3),
    shell(4.0, 0.2, 0.25),
];

const GLASS: [TableMode; 6] = [
    ring_mode(2, 1.0, 1.0),
    ring_mode(3, 0.45, 0.7),
    ring_mode(4, 0.25, 0.5),
    ring_mode(5, 0.15, 0.4),
    ring_mode(6, 0.1, 0.3),
    ring_mode(7, 0.06, 0.25),
];
