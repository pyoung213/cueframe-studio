# Shared DSP primitives

Processors take finite, mono Float32 samples. Use separate instances per
channel. Constructors and delay configuration run outside audio processing.
The sample methods allocate no memory. Reset a delay between independent runs.

## Controls and subnormals

`LinearRamp` interpolates from its most recently emitted value to a new target
in a specified number of samples. Zero samples applies the target immediately.
Supply finite control values. `LogRange` maps normalized positions to strictly
positive bounds with equal ratios per equal distance and provides the inverse.
Use Hz endpoints for frequency controls and `from_db` for a gain taper linear
in decibels. Out-of-range positions and values clamp at the endpoints.
Amplitude conversion uses 20 log10(gain); zero gain yields negative infinity.

`flush_subnormal` maps IEEE 754 binary32 subnormals to same-sign zero and
preserves normals. Recursive state below the Float32 normal range is also
flushed. The software guard leaves the host thread’s floating-point mode
intact; nice-plug 0.4.2 flags hardware FTZ as unsafe under Rust semantics.
Neutral Utility and host bypass retain their existing bit-preserving behavior.

## Fractional delay

`FractionalDelay::new` preallocates a circular buffer for an inclusive maximum
delay in samples. `set_delay` rejects invalid values and preserves the previous
tap. Zero returns the current sample after the subnormal guard. The Lagrange mode interpolates four taps
with the requested delay between the middle taps for delays of at least one sample.
The allpass mode cascades an integer delay with a first-order Thiran filter,
whose DC group delay supplies the remainder. For delays of at least half a
sample, the allpass section operates between 0.5 and 1.5 samples to limit
ringing. Shorter fractional delays can ring near Nyquist. Integer delays read the
tap exactly. Abrupt tap changes can produce transients. See Julius O. Smith’s
[Delay-Line Interpolation](https://www.dsprelated.com/freebooks/pasp/Delay_Line_Interpolation.html).

## Numerical checks

The K-00 fixture pipeline renders float64 reference vectors for ramps, tapers,
subnormals and both delay modes. Rust allows one Float32 epsilon for ramped
products, two for delay output, and two epsilons relative error for positive frequency
and gain tapers. The gain-to-decibels comparison allows 2e-5 dB. Subnormal tests also compare signed
zero bits and the smallest normal. Run `cargo test --locked -p dsp` from
`plugins`. Regenerate each reference with `./scripts/golden BLOCK` at repo root.

## Filters

`Design::new(response, cutoff_hz, q, sample_rate_hz)` accepts a finite
positive Q and a cutoff strictly between DC and Nyquist. Bell and shelf gain
is in dB and must correspond to a normal Float32 amplitude. Invalid designs
return `None`. Both filter types keep Float64 state and accept and return one
Float32 sample. Their `reset` methods clear the history and preserve the design.

`Biquad` implements the normalized transposed direct-form II realization of
the [RBJ Audio EQ Cookbook](https://www.w3.org/TR/audio-eq-cookbook/).
Construction also rejects coefficients whose rounded denominator fails the
second-order stability conditions. `StateVariable` implements Andrew Simper’s
[trapezoidal integrated SVF](https://cytomic.com/files/dsp/SvfLinearTrapOptimised2.pdf).
Both support low-pass, high-pass, unity-center band-pass, notch, allpass,
peaking EQ and low/high shelves. At the cutoff, a low/high pass has magnitude
Q; a shelf is halfway to its specified gain in dB. Shelf Q controls damping.

Design updates preserve filter history and allocate no memory. Calculate
designs at control rate. A rejected biquad update preserves its previous
design. Abrupt coefficient changes can cause transients. Prefer the SVF for
modulated cutoffs and choose Q for the required decay time. At extreme Q,
the SVF damping can round away.

`Design::magnitude_at(frequency_hz, sample_rate_hz)` evaluates the analog
prototype at the prewarped frequency, which equals the digital response of
both realizations; editors draw curves with it. Rust tests measure the impulse
response at DC, cutoff and Nyquist to within 2e-6 linear gain, check
`magnitude_at` against that measurement within 2e-5 and verify that a decaying tail falls below −120 dBFS.
`./scripts/golden filters` uses SciPy to prewarp analog prototypes, apply the
bilinear transform and render each response. Both Rust implementations match
the independent renders to an absolute error of 1e-6 per sample.

### Ladder filter

`filter::ladder::Ladder` is the INS-01b voice filter: four one-pole stages
`s ← s + g·(x − s)` in a loop with global feedback. It follows the transistor ladder
of R. A. Moog's US patent 3,475,623, in the explicit discrete form studied by T.
Stilson and J. Smith ("Analyzing the Moog VCF with Considerations for Digital
Implementation", ICMC 1996). The per-stage saturation form follows A.
Huovilainen ("Non-linear Digital Implementation of the Moog Ladder Filter",
DAFx-04), with a rational function in place of tanh. It is mono, keeps Float64
state, and processes one Float32 sample per call. Each call runs the kernel
twice on the held input, and each kernel step does the following:

- u = f(drive · x + 10⁻¹⁶ − k · f(s4)) in the normal kernel. Only the input and
  the fed-back last stage saturate, and the stages are linear.
- The warm kernel instead saturates inside every stage,
  `s ← s + g·(f(x) − f(s))`, with u = drive · x + 10⁻¹⁶ − k · s4. For small
  and moderate signals its passband stays close to linear, because each stage's
  f(x) − f(s) cancels as s tracks x. u itself stays linear, so the warm HP12 and
  HP24 taps never saturate: at resonance 2 and drive 1 a full-scale saw can
  peak near +19 dBFS. Near
  and above cutoff, where the stages lag, it distorts more: with a 110 Hz sine
  into a 440 Hz cutoff, H3 is about 11 dB higher.
- f(x) = x / (1 + x²/4) is the rational saturator. It is odd and peaks at 1 for
  |x| = 2, so only odd harmonics appear. Beyond |x| = 2 it folds back rather
  than holding. At drive 1 (×4.3) an input above about 0.46 folds, and a louder
  input can come out quieter.
- Stage 2's input is averaged over two kernel steps. That adds a quarter of a
  host sample of loop delay.
- The 10⁻¹⁶ seed lets the filter self-oscillate from silence.

Taps: LP12 = s2, LP24 = s4, BP12 = s1 − s2, BP24 = s2 − 2 s3 + s4 (f(s4) in the
normal kernel), HP12 = u − s1, and HP24 = ((u − s3) + 3 (s2 − s1)) · 2.5 /
(4 + drive gain). HP24 is three-pole near cutoff. The averaged stage leaves a
first-order leak. At a 3.4 kHz cutoff it is about −58.5 dB at 27.5 Hz and
48 kHz, and 5.5 dB lower at 96 kHz; higher cutoffs leak slightly less. Far
below cutoff it falls at 6 dB per octave.

`cutoff_hz` is the nominal LP24 peak at a `resonance` of 1.0. The ladder maps it
to a position x = ln(`cutoff_hz` / 10.35) / ln 21341.28, so x = 0.4 is 558 Hz
and x = 0.7 is 11.1 kHz. The stage pole follows a pitch
law at twice the sample rate: pitch p = 1.4381 x − 0.038 and
a = exp(−2π · 13.75 · 2^(10p) / (2 fs)), with g = 1 − a. Above
p = (log₂(2 fs / 13.75) − 1)/10 the pole holds at e^−π. The feedback is
k = 1.2 · `resonance` · (3a(2.741973a² − 6.303611a + 4.248185) + 0.8844), a
cubic in the pole that keeps the loop gain nearly level across the range. Linear
loop gain reaches one at a `resonance` (the sum of the two INS-01 resonance
controls, clamped to 0–2) between 1.128 and 1.158 at every cutoff and rate. The cutoff clamps to 10 Hz … fs/2. The peak sits about 1 % below
the cutoff at low cutoffs and rises above it near the top: about 4 % high at
4 kHz and 9 % high at 11 kHz, at 48 kHz. Up to 1.5 kHz, a `resonance` of 1.13
raises it another 2–4.5 %; around 22 kHz at 48 kHz, 1.13 is already past the
threshold.
Above the threshold, saturation pulls the limit cycle flat. Self-start from the
seed is slow at low cutoffs.
`drive` (0–1) is an input gain interpolated in dB through 0, 9.7, 11.6, 12.3 and
12.7 dB at 0, ¼, ½, ¾ and 1. `tracked_cutoff_hz(cutoff, keytrack, note)` adds
`keytrack` × (note − 8.3)/12 octaves. Inputs clamp to ±10⁴, non-finite input
samples count as silence, and non-finite controls fall back to the last cutoff,
zero resonance and zero drive.

Tests check:

- the LP24 peak at cutoffs of 76 Hz–11.1 kHz (x = 0.2–0.7) against peaks
  measured from 75.5 Hz to 12.2 kHz, within 1.5 % (3 % at the top), and within 1.5 % of the cutoff up to 1.5 kHz at 44.1–96 kHz,
  rising 2–4.5 % at 1.13;
- the pole's pitch law and its hold at e^−π;
- slopes of −24, −12, ±6 and ±12 dB per octave for LP24, LP12, BP12 and BP24,
  and +6 for HP12;
- the HP24 leak at a 3.4 kHz cutoff: its level, its 6 dB per octave slope and
  its 5.5 dB drop at 96 kHz;
- the HP24 passband at 20·log₁₀(2.5 g/(4 + g)) for drive gain g, within
  0.1 dB;
- the saturator's peak and fold-back;
- the drive gain points within 0.05 dB;
- H2 below −90 dB and the warm kernel's H3 lift near cutoff;
- no oscillation from silence at 1.12, but a limit cycle at 1.2 within 5 % of
  the cutoff in both kernels, louder at 2.0;
- ring-down at a 558 Hz cutoff of 100, 66 and 30 dB per 0.1 s at 1.0, 1.05
  and 1.1, each within 10 %;
- keytracking, the clamps and non-finite values;
- reset.

The `ladder` golden fixture replays eleven cases, every tap and both kernels,
including self-oscillation and an out-of-range cutoff, through a Float64 NumPy
model. Rust matches within two Float32 epsilons. The model's tests check
independently, from the eigenvalues of the linear two-step kernel, that the loop
is stable at 1.128 and unstable at 1.158 for 60 cutoffs from 10 Hz to fs/2 at
each of 22.05, 44.1, 48, 96 and 192 kHz.

### Analog ladder filter

`filter::moog::Moog` (K-14) models the transistor ladder itself rather than
matching another synth's filter as INS-01b does. It takes the
same stage equation from the same sources, Huovilainen's
`dy/dt = ωc (tanh(x) − tanh(y))` (DAFx-04) on Moog's four-pole topology (US
patent 3,475,623; Stilson and Smith, ICMC 1996). It then changes how that
equation is discretised, which fixes the three weak points of the INS-01b
ladder:

- **Zero-delay feedback.** Each stage is a trapezoidal (TPT) one-pole, and the
  global feedback is solved within each sample, without a unit delay
  (Zavalishin, *The Art of VA Filter Design*, 2018, ch. 3 and 5). The ladder
  needs no half-sample averaging and no phase-condition solve. At small signals
  it is the bilinear transform of the analog ladder 1/((1 + s)⁴ + k),
  prewarped at the cutoff. g = tan(π fc / fs) at the running rate, k = 4 ×
  `resonance`, and the cutoff reaches 0.45 fs.
- **Saturation without fold-back, solved exactly.** Each trapezoidal stage is
  `y = s + g (tanh x − tanh y)`, with `s ← 2y − s`. Every sample solves the
  stages and the feedback node `u = target − k y₄` together, to a relative
  10⁻¹². The first guess comes from the linear ZDF ladder, with each stage's
  gain set to its secant slope `(tanh x − tanh y)/(x − y)` from the previous
  sample. Newton's method then runs on all five unknowns. Its Jacobian is a
  ladder too, so each step solves in closed form with five tanh calls. Two or
  three steps are usual. If Newton has not settled after eight steps, a
  fallback takes over. It solves the feedback node by Newton's method inside a
  bracket, using the NR `rtsafe` rule to bisect whenever a step does not halve.
  Each stage is solved the same way inside `[c − g, c + g]`. Every stage is
  monotone, so the root is unique and the fallback always converges. The
  saturation is odd, so only odd harmonics appear. tanh never turns back, so
  no stage folds: a louder stage input always gives a larger stage drive. At
  zero resonance and full drive, the fundamental rises monotonically (within
  0.01 dB) for a 100 Hz tone up to 10⁴, and for a 12 kHz tone into an 18 kHz
  cutoff at every factor. A 100 Hz tone levels off near 0.16. With resonance,
  saturation also reshapes the resonant peak. A tone near a high cutoff can
  then lose a little level as it gets louder: about 0.9 dB from 0.25 to 0.5
  for 12 kHz into 21.6 kHz at resonance 0.5. The analog circuit behaves the
  same way, and nothing like INS-01b's fold-back occurs.
- **Oversampling.** `Moog::new(rate, factor)` runs the loop at 1×, 2× or 4×
  through the K-04b half-band chain. `latency()` reports the round trip: 0, 47
  or 56 samples. A 7 kHz, −6 dBFS sine at full drive into an 18 kHz cutoff
  leaves its 5th-harmonic image at 13 kHz near −20 dB at 1×, below −50 dB at
  2× and below −90 dB at 4×.

Controls: `resonance` 0–1.2 self-oscillates from 1.0 (k = 4). `drive` 0–1 is
0 to +24 dB into the stages, removed again at the output, so the small-signal
gain stays at 0 dB and only the saturation changes. `compensation` 0–1 adds
c·k to the input gain. As on the hardware, resonance otherwise costs
20 log₁₀(1 + k) dB of bass, so 1 restores a 0 dB low-pass passband. The
high-pass and band-pass taps divide the extra gain back out, so compensation
leaves their small-signal levels unchanged. It still drives their stages
harder.

Taps mix the stage outputs y₀ = u … y₄ binomially: LP24 = y₄, LP12 = y₂,
BP12 = 2(y₁ − y₂), BP24 = 4(y₂ − 2y₃ + y₄), HP12 = u − 2y₁ + y₂ and
HP24 = u − 4y₁ + 6y₂ − 4y₃ + y₄. These are the exact (s/(1 + s))ⁿ and
s/(1 + s)² forms, so every tap has its full slope and no leak. At zero
resonance the BP peaks and HP passbands are 0 dB. Resonance raises the BP
peaks, for example by 6 dB at 0.5.

Cost on an M-series core: about 4–6 ms per second of mono audio at 1×,
10–13 ms at 2× and 19–23 ms at 4×, with heavier drive and resonance at the
top of each range. The INS-01b ladder takes about 1.7 ms, or 2.9 ms with the
warm kernel.

At or above the threshold, the input carries ±10⁻⁷ white noise from the
oscillator module's seeded `WhiteNoise`, standing in for the hardware's
thermal noise. Self-oscillation
therefore starts quickly. At resonance 1.2 it reaches half its level within
0.7 s at 100 Hz, 70 ms at 1 kHz and 15 ms at 5 kHz, compared with about 3 s
at 100 Hz for INS-01b. Below the threshold no noise is added, and silence
stays exactly zero. At 1.01 the limit cycle sits within 0.5 % below the
cutoff. Stronger resonance compresses the stages and pulls it flat, by
0.4–4 % at 1.2, as on the analog circuit. Inputs clamp to ±10⁴. Non-finite
input counts as silence. A non-finite cutoff keeps the last one, and other
non-finite controls fall to zero.

Tests check:

- the small-signal LP24 response against the prewarped analog ladder within
  0.01 dB, from 20 Hz to 0.45 fs, at 44.1, 48 and 96 kHz, for cutoffs of
  50 Hz to 0.45 fs and resonance up to 0.95. With 2× and 4× oversampling, the
  passband to 0.4 fs is within 0.05 dB. The K-04b half-band chain takes about
  0.1 dB at 0.45 fs;
- each tap's slope, and the 0 dB BP peaks and HP passbands at zero resonance;
- compensation, which gives −20 log₁₀(1 + k) dB of bass when off and 0 dB when
  full;
- 0 dB small-signal gain at any drive, a fundamental that never falls as the
  level rises, and H2 below −200 dB;
- the alias image levels above;
- an impulse that decays second by second at 0.9, 0.99 and 0.999 and grows at
  1.01, exact silence below the threshold, and the pitch and start-up figures
  above at 1× and 2×;
- the stage solve from any guess, including guesses where unguarded Newton
  steps ping-pong, and agreement between the Newton solve and the bracketed
  fallback on 2000 random states;
- reset, clamps, non-finite values, and refused factors and rates.

The `moog` golden fixture replays ten cases through a Float64 NumPy model.
They cover every tap, all three factors, compensation, self-oscillation with
noise, and full drive near the cutoff. Rust matches within two Float32 epsilons. Separately, the model's
tests compare its small-signal response with SciPy's `bilinear` of the analog
ladder within 0.01 dB.

The synth voice uses it at 1× when a part's `FilterPatch::analog` is set
(K-14b), with the part's summed resonance divided by 1.14 so both filters
self-oscillate at nearly the same setting (the analog ladder at 1.14, the
classic between 1.128 and 1.158), with compensation off. Changing the
flag mid-note resets the incoming filter and crossfades to it over 10 ms
(`FILTER_SWITCH_MS`). Reversing it mid-fade keeps both filters running and
turns the fade around from its current mix; a new note starts on the patch's filter without a fade.

## Waveshapers

`shaper::Curve` gives four static curves and their closed-form antiderivatives
in Float64: `Tanh`; `SoftClip`, the cubic 1.5x − 0.5x³ inside ±1 and ±1
beyond; `HardClip` at ±1; and `BiasedTanh { bias }`, tanh(x + b) − tanh(b),
which passes through the origin and compresses positive swings harder for
positive b (even harmonics). Apply drive before the shaper and trim after it.

`AntialiasedShaper` implements first-order antiderivative anti-aliasing
(Parker, Zavalishin and Le Bivic, "Reducing the Aliasing of Nonlinear
Waveshaping Using Continuous-Time Convolution", DAFx-16): the output is the
difference of antiderivatives over the input step, divided by the step. When
the step is below 1e-5 it evaluates the curve at the step midpoint instead.
The method delays the signal by half a sample. In a linear stretch of a curve
it reduces to a two-sample average, |H| = cos(πf/fs): −3 dB at 12 kHz, −6 dB
at 16 kHz and −11.7 dB at 20 kHz at 48 kHz, so run it oversampled (K-04b) when
the top octave matters. A held input settles exactly on the static curve. After
an infinite input the output stays NaN until `reset`, so callers must keep
input finite. Use one instance per channel and `reset` between independent
runs.

Tests check each antiderivative by central difference (1e-6) and the
midpoint behavior on slow ramps away from curve kinks (2e-6). For a 5 kHz tone
driven ×4 at 48 kHz, folded harmonics below 8 kHz carry at least 18 dB less
power than the naive curve followed by the same two-sample average (measured
21–25 dB). Above 8 kHz first-order ADAA is no better than that average
(measured 0.6–3.8 dB worse in total). The `shaper` golden fixture integrates
each curve numerically with SciPy `quad`, independent of the Rust
antiderivatives, and holds its last 16 frames so the midpoint branch is
compared; Rust matches it within two Float32 epsilons.
Oversampling (K-04b) is needed for the near-Nyquist aliases.

## Oversampling

`Oversampler::new(factor)` accepts 1, 2, 4 or 8 and preallocates its stages.
Each base-rate sample, `upsample` writes `factor` samples and `downsample`
reads `factor` samples back to one (shorter slices panic). Process the nonlinearity between them,
one instance per channel. `latency()` is the whole-sample round-trip delay at
the base rate: 0, 47, 56 and 60 samples. Report it to the host.

Every 2× stage is a linear-phase half-band FIR, a Kaiser-windowed sinc with
β from Kaiser's formula for 100 dB stopband (Oppenheim and Schafer,
*Discrete-Time Signal Processing*, Kaiser window design method), normalized to unity DC gain, run
in polyphase form with Float64 state. Stage 1 uses 95 taps, so at 48 kHz it
passes to 20 kHz with under 1e-4 dB ripple and stops above 28 kHz. Stages 2
and 3 use 35 and 31 taps, each padded with a zero at both ends so the
cascade's latency stays a whole number of base samples.

Tests check the designs (symmetry, zero even offsets, unity DC), passband
ripple under 1e-4 dB to 20 kHz, stopband within 1 dB of 100 dB, round trips
that reproduce 1–19 kHz tones delayed by `latency()` within 2e-5, images and
folded 30 kHz content at least 95 dB down, and folded hard-clip harmonics
(5 kHz driven ×8) cut by at least 12, 14 and 15 dB at 2×, 4× and 8×
(measured 14.3, 16.6 and 17.2 dB). The `oversampling` golden fixture designs
the same filters with SciPy `firwin` and runs `upfirdn`, linear and with a
hard clip between up- and downsampling; Rust matches within two Float32
epsilons.

## Saturator

`saturator::Saturator` is one channel of the FX-02 chain: upsample, drive,
`AntialiasedShaper`, downsample, a 10 Hz second-order high-pass (Q 1/√2) that
removes the DC the asymmetric curve adds, tilt, then a dry/wet mix and output
trim.
`new(curve, factor, sample_rate_hz)` accepts the factors in `FACTORS` (1, 2,
4 and 8) and preallocates every oversampler, so `set_factor` and `set_curve`
can run during processing. Changing the factor clears the new oversampler and
the shaper, and moves the dry delay to the new `latency()`, the oversampler's
round trip in whole base samples (0, 47, 56 or 60). The change itself is not
crossfaded. `process(input, controls)` takes drive and output trim in dB, the
tilt in dB and the mix from 0 (dry) to 1 (wet).

Drive multiplies the oversampled signal before the shaper. Tilt is an SVF high
shelf at 1 kHz with Q 1/√2 and its gain clamped to ±12 dB, followed by a trim
of −tilt/2 dB, so the low end moves by −tilt/2 and the top by +tilt/2 while
1 kHz stays at unity. The dry path is the input delayed by the latency,
so zero mix returns it bit for bit.

Tests measure a −60 dBFS tone at unity through tanh and hard clip (the
cubic's 1.5 slope and the biased tanh's 1 − tanh²(0.4) otherwise) within
0.01 dB at every factor, the tilt at 40 Hz, 1 kHz and 16 kHz within 0.05,
0.01 and 0.15 dB, no second harmonic above −100 dB for tanh, a settled mean below 1e-4 for the
biased tanh at +24 dB, and folded
harmonics below 20 kHz of a 5 kHz tone through hard clip at +18 dB: −28,
−54, −65 and −83 dB relative to the fundamental at 1×, 2×, 4× and 8×
(asserted as at least 20, 6 and 12 dB improvements per step). The
`saturator` golden fixture rebuilds the chain from the SciPy oversampling,
quadrature ADAA and bilinear shelf references; Rust matches within two Float32
epsilons.

## Equalizer

`equalizer::Equalizer` is the stereo FX-03 chain: `BANDS` (8) bands in series
and a linear output gain. Each `Band` has a `Shape` (low cut, low shelf, bell,
notch, high shelf, high cut), frequency, gain in dB, Q and, for cuts, a stage
count from 1 to `MAX_STAGES` (4). A cut of n stages is a Butterworth
high- or low-pass of order 2n; stage k (from 0) has Q 1/(2·cos((2k+1)π/4n)),
and the band's Q scales the last, highest-Q stage by Q/(1/√2). Frequencies are
clamped to 10 Hz–0.49 × the sample rate, Q to 0.025–40 and gain to ±30 dB.
`Band::effective_frequency_hz` and `highest_frequency_hz` give the clamped
frequency and its upper bound, or `None` when the rate leaves no range.

`process(frame, bands, output_gain)` takes the band settings every sample.
Frequency, gain and Q changes retune the SVFs in place. Switching a band on or
off, or changing its shape or stage count, fades the band's wet/dry mix to
zero over `FADE_MS` (5 ms), swaps the filter with cleared history and fades
back in; the dry signal passes in between. A band that is off skips its
filters, is not retuned while its controls move, and passes its input bit for
bit. `Band::magnitude_at` and
`response_db(bands, frequency_hz, sample_rate_hz)` give the analytic curve;
`Curve::new(bands, sample_rate_hz)` designs the enabled stages once so
`db_at` can trace many frequencies.

Tests check measured sine gains against `response_db` within 0.01 dB at eight
frequencies through a full eight-band setting, −3.0103 dB at every cut corner,
an asymptotic slope of 20·log10(2) dB per octave per filter order, the
resonant peak a raised cut Q adds, fades without steps larger than the settled
signal's, and frequencies above Nyquist. The `equalizer` golden fixture builds
the chain from the SciPy bilinear prototypes, rounding to Float32 after every
stage; Rust matches within two Float32 epsilons.

## Dynamics

`dynamics` holds the building blocks for compressors, limiters and transient
shapers (D. Giannoulis, M. Massberg and J. D. Reiss, "Digital Dynamic Range
Compressor Design — A Tutorial and Analysis", JAES 60(6), 2012).

`coefficient(time_ms, sample_rate_hz)` is the one-pole factor
exp(−1/(τ·fs)): a step reaches 1 − 1/e of its target after τ. Zero time
follows the input; a negative or non-finite time or rate returns `None`.
`Ballistics` is the smooth branching detector with Float64 state flushed below
the Float32 normal range: it uses the attack time while the target is above
the state and the release time otherwise, so feed it a quantity that rises on
onsets (level, or gain reduction as a positive number of dB), not a negative
gain. `PeakDetector` runs it on |x|. `RmsDetector::new(time_constant_ms, …)`
averages x² with one time constant and returns the square root. Detectors
return linear amplitude; convert with `taper::gain_to_db` (silence gives −∞).
Non-finite samples count as silence in the detectors, so one bad sample
cannot latch them.

`GainComputer::new(threshold_db, ratio, knee_db)` is the static curve with a
quadratic soft knee of width `knee_db` centred on the threshold. Ratio is 1 or
more, `f32::INFINITY` for a limiter. `gain_db` is computed directly from the
overshoot (exact in Float32 above the knee): 0 dB for −∞ or NaN input and
−∞ for +∞ input. `output_db` is input plus gain.

`Lookahead::new(delay_samples)` delays the audio by `delay_samples` and
returns, with each delayed sample, the largest level over the newest
`delay_samples + 1` inputs (a monotonic queue, constant amortized work).
`process(x)` uses |x| as the level; `process_sidechain(audio, level)` takes
the level from elsewhere, such as `TruePeak`, whose own latency the caller
adds to the delay. A NaN level counts as 0; +∞ is kept. The window maximum
tells a limiter a peak is coming `delay_samples` early: it still needs its
own gain smoothing (for example a hold and a ramp no longer than the delay)
to be fully down when the peak leaves the delay.

`TruePeak` estimates inter-sample peaks with the ITU-R BS.1770-4 Annex 2
48-tap, 4× polyphase interpolator (the same coefficients as the analyzer's
`TruePeakMeter`). `process` returns the largest of the four interpolated
magnitudes for each input, `interpolate` all four in time order. Non-finite
input counts as silence. The filter's group delay is 5.875 base samples; an
impulse peaks at `LATENCY_SAMPLES` = 6. (The Swift meter correlates rather
than convolves, so its phases run in the opposite order and its sample-phase
lag reads 5; the maxima agree, the latency constants do not.)

Tests check the time constants to 1e-6, a held sine crest, RMS of a sine within
0.1 %, knee continuity and its edges, the lookahead delay and window maximum
against brute force, a 12 kHz sine sampled at ±45° (samples −3.01 dBFS) read
within 0.3 dB of 0 dBTP, 100 Hz–5 kHz sines within 0.2 dB, and DC settling on
the larger phase sum, and NaN and ±∞ handling in every block. The `dynamics`
golden fixture renders the detectors (the peak loop mirrors the Rust update, so
its time constants are checked by the unit tests; RMS goes through SciPy
`lfilter`), the gain computer and the true-peak estimator
(SciPy `upfirdn` with the interleaved taps); Rust matches within two Float32
epsilons (the gain computer compared as linear gain).


## Compressor

`compressor::Compressor` is the stereo FX-04 chain after Giannoulis et al.
(the log-domain, smooth-branching design in the [Dynamics](#dynamics)
reference). Each sample:

1. With `sidechain_hpf_hz` set, each channel's detector copy passes a
   second-order Butterworth high-pass (Q 1/√2, clamped to 10 Hz–0.49 × the rate);
   the audio path is never filtered. Switching the filter on clears its history.
2. The channels are linked through max(|L|, |R|). `Detection::Peak` uses that
   value directly; `Detection::Rms` feeds it to an `RmsDetector` with a
   `RMS_WINDOW_MS` (10 ms) time constant.
3. `GainComputer` turns the level in dBFS into gain reduction, which a
   `Ballistics` detector smooths with the attack and release times.
4. The gain is makeup − reduction in dB, where makeup is the manual makeup plus,
   with `auto_makeup`, −G(0 dBFS), capped at `MAX_MAKEUP_DB` (+24 dB). Both
   channels get the same gain, blended with unity by `mix`.

`process(frame, controls)` re-applies changed controls. Invalid times, curve
settings, makeup or mix keep the last valid ones, and auto makeup always
follows the curve in use. The RMS detector runs every sample, so switching
detection picks up the current level. `gain_reduction_db()` reports the smoothed
reduction for metering, and `reset()` releases it.
`Controls::static_output_db(level_db)` gives the steady-state output level for
a steady detector level, with makeup and mix applied, for drawing the curve.
The level is what the detector sees (peak or RMS, after any sidechain filter),
so it equals a DC input level with the filter off. The compressor editor marks
the curve at the input sample peak, which reads above the RMS level of a sine; invalid
curve settings or a non-finite makeup or mix return the input unchanged.

Tests check unity ratio and zero mix bit for bit, the static curve for DC
within 1e-3 dB for both detectors, `static_output_db` against settled DC
levels within 1e-3 dB across knee, makeup, auto makeup and mix, the 1 − 1/e attack and 1/e release points,
auto makeup restoring 0 dBFS, the makeup cap, invalid controls mid-stream
leaving the output bit-identical to the valid run, RMS switching without stale
level, the sidechain filter cutting at
least 12 dB of bass-driven reduction, linked gain and linear mix. The
`compressor` golden fixture replays the chain sample by sample in SciPy with
the same Float32 rounding; Rust matches within two Float32 epsilons.

## Echo

`echo::Echo` is the stereo FX-06 feedback delay. Each sample it:

1. Glides the delay time toward `time_ms` (clamped to 1–4000 ms) with a one-pole
   `TIME_GLIDE_MS` (50 ms) time constant, moving at most
   `MAX_GLIDE_SAMPLES_PER_SAMPLE` (1) per sample, so playback runs between a
   stop and double speed and never races through the buffer; a jump from
   0.25 s to 4 s takes 3.75 s. `snap_time` jumps there instead.
2. Reads each line before writing, with four-point Lagrange interpolation
   ([Smith, Delay-Line Interpolation](https://www.dsprelated.com/freebooks/pasp/Delay_Line_Interpolation.html))
   at a delay of at least two samples, so a whole-sample time returns the
   input exactly.
3. Sends each tap through a Butterworth high-pass and low-pass (SVF, Q 1/√2) and
   tanh(g·x)/g, where g is the drive gain. That has unity small-signal gain and
   keeps each returned sample within ±1/g, so feedback up to 1 stays bounded.
4. Writes input plus feedback × return; with `ping_pong` the left line gets the
   mono input plus the right return and the right line gets the left return.
5. Attenuates the wet taps by `duck_db` × the input's linked peak envelope
   (5 ms attack, 200 ms release, capped at 1) in dB, and mixes them with the dry
   signal.

Both lines are preallocated for 4 s at construction. Tests check bit-exact
zero mix and whole-sample timing, −6.02 dB per repeat at feedback 0.5 within
0.05 dB, ping-pong alternation, the loop high-cut darkening repeats, bounded
full feedback, 12 dB ducking at 0 dBFS within 0.05 dB, the 1 − 1/e glide point,
the one-sample-per-sample cap, timing across the buffer wrap and at 4 s, NaN
controls that leave the lines clean, and reset. The `echo` golden fixture replays the loop sample by sample in
SciPy with direct-form biquads from the bilinear transform instead of the SVF,
so the filters are checked against an independent realization; Rust matches
within 1e-6, the bound of the filter parity tests.

## Limiter

`limiter::Limiter` is the FX-05 stereo look-ahead true-peak limiter. Each
sample it:

1. Applies `input_db` (clamped to −24…+36 dB), silencing non-finite results
   and clamping the rest to ±`MAX_SAMPLE` (10⁴, +80 dBFS) so the running sums
   keep their precision, and measures the louder channel's peak as the larger of
   the K-05 `TruePeak` reading (4× polyphase, ITU-R BS.1770-4 Annex 2) and the
   sample's own magnitude, delayed to line up with the meter. The BS.1770 filter
   alone reads a lone sample 0.25 dB low.
2. Computes the reduction needed to bring that peak to `ceiling_db` (clamped to
   −60…0 dBTP), holds its maximum over the look-ahead window and releases it as
   a one-pole in dB with `release_ms`; attack is instant.
3. Converts the held reduction to linear gain and smooths it with two cascaded
   moving averages of `L/2 + 1` samples, where `L` is `LOOKAHEAD_MS` (5 ms)
   rounded to an even sample count. The hold spans both averages, so the
   smoothed gain has fully reached each peak's reduction when that peak leaves
   the audio delay.
4. Applies the gain to the audio delayed by `L` plus the detector's six samples
   (246 samples at 48 kHz, `latency_samples()`). If the ceiling has dropped since
   a sample was measured, the difference is applied as extra gain at the delay's
   exit, so the output never passes the current ceiling while the change works
   through the look-ahead. This is conservative: for one look-ahead after a drop,
   peaks already measured against the lower ceiling are reduced twice (a 12 dB
   drop ramped over 10 ms dips peaks about 7 dB further for 5 ms).

`gain_reduction_db()` reports the released envelope from step 2;
`applied_gain()` reports the linear gain step 4 last applied, averaging and
ceiling-drop term included, which is what a meter should show.

Input below the ceiling passes through delayed and unchanged, apart from
subnormals flushed to zero. The ceiling holds on the BS.1770-4 meter, which
defines dBTP, and in sample peaks. A 16× windowed-sinc reconstruction, which
sees between the meter's four phases, reads 0.07 dB over on noise band-limited
at 16 kHz and driven +18 dB, and 1.5 dB over on full-band white noise, whose
energy near Nyquist the BS.1770 filter under-reads.

Tests check passthrough; 12 and 11.025 kHz sines at +12 dB within 0.001 dB of
the ceiling on both the BS.1770 meter and the sinc reconstruction; +18 dB noise
bursts on the meter, and within 0.1 dB on the reconstruction when band-limited;
impulse and square sample peaks at 22.05–192 kHz with the latency at each rate;
a ceiling stepped and ramped mid-stream checked sample by sample; non-finite,
overflowing and huge input held under the ceiling; 12 dB of settled reduction; the release curve against
exp(−t/τ) within 0.002 after the hold; a shared stereo gain; reset; NaN
controls; and the applied gain matching the measured attenuation sample by
sample while the ceiling drops. The `limiter` golden fixture replays the chain in SciPy over 2048
frames with `upfirdn` true-peak metering, a sliding-window maximum and
convolution moving averages; Rust matches within two Float32 epsilons.

## Modulator

`modulator::Modulator` is the FX-07 stereo chorus, flanger and phaser. A sine
`Lfo` (K-07) per channel sweeps the effect; the right LFO leads by
`spread` × 180°. Each sample, per channel:

- **Chorus**: reads the delay line at 15 ms ± `depth` × 10 ms (5–25 ms) with the
  echo's four-point Lagrange read-before-write line, then writes the input plus
  `feedback` × the tap.
- **Flanger**: the same comb at 0.5 ms + `depth` × 5 ms × (1 + LFO)/2
  (0.5–5.5 ms), so negative feedback moves the peaks to the notches.
- **Phaser**: six first-order allpasses, H(z) = (a + z⁻¹)/(1 + a z⁻¹) with
  a = (tan(πf/fs) − 1)/(tan(πf/fs) + 1), swept around 1 kHz by ±`depth` × 3
  octaves (clamped to 10 Hz–0.45 fs), with the last stage's previous output
  fed back to the input. The chain passes DC and Nyquist unchanged, so ±0.95
  feedback boosts one of them by 26 dB whatever the sweep.
  At the swept frequency each stage shifts by 90°, so six give 540°, and an
  equal mix cancels it.

The output is (1 − `mix`) × dry + `mix` × wet, exact at both ends.
`modulator::magnitude(controls, lfo, fs, f)` evaluates that output's gain at
frequency f for a held LFO value: the comb z⁻ᴰ/(1 − `feedback`·z⁻ᴰ), or the
phaser A⁶/(1 − `feedback`·z⁻¹A⁶), mixed with the dry path, with z⁻ᴰ taken
through the line's four Lagrange weights. `comb_extrema_spacing_hz` gives the
spacing of the comb's notches and peaks, fs/(2D), and `lfo_phase` reads the
left LFO's phase, before the spread offset. Rate is
clamped to 0.01–20 Hz and feedback to ±0.95; non-finite controls count as 0
and a mode change clears the lines and allpasses. A full-depth chorus above
about 15.9 Hz sweeps faster than real time, so its pitch briefly runs
backwards. The delay lines hold 25 ms,
preallocated. Tests check the dry mix bit for bit, a still chorus delaying by
exactly 15 ms, the chorus and flanger sweep ranges within 0.01 ms recovered from
a ramp input (Lagrange reads a line exactly), mirrored stereo delays at 180°
spread, the LFO period and phase readout, `magnitude` against the steady-state
gain of a held sweep within 0.6 % for all three modes at 0, 0.6 and −0.8
feedback at 48 kHz and at 44.1 kHz (fractional delays) up to 18 kHz, the still flanger's 1 kHz notch and the still phaser's
1 kHz cancellation, bounded ±0.95 feedback in every mode, reset and mode
changes, and NaN controls. The `modulator` golden fixture replays all three
modes in a NumPy model over 4096 frames, including 20 Hz sweeps at ±0.95
feedback; Rust matches within two Float32 epsilons. The model's still phaser
is checked separately against SciPy `lfilter` on the closed-loop transfer
function, and its sweep against quadrature at 125 Hz and 8 kHz.

## Reverb

`reverb::Reverb` is the FX-08 stereo reverb: early reflections followed by an
eight-line feedback delay network (Jot and Chaigne, *Digital delay networks for
designing artificial reverberators*, AES 1991). Each sample it:

1. Sums the input to mono (non-finite samples count as 0), writes it to a
   pre-delay ring, and reads six early reflection taps 7–37 ms (× `size`)
   behind `predelay_ms` (0–200 ms), panned with fixed left and right gains.
2. Reads the eight delay lines (29.7–73.1 ms × `size`, rounded to whole
   samples) with the Lagrange line, each wobbled by up to ±0.3 ms ×
   `modulation` by its own slow sine LFO (0.21–0.63 Hz).
3. Low-passes each tap with a one-pole at `damping_hz` (clamped to 20 Hz or
   more, off at or above 0.45 fs), scales it by g = 10^(−3·D/(T60·fs)) so every
   loop loses 60 dB per `decay_s` (0.1–30 s) at DC, mixes the eight through an
   orthonormal 8×8 Hadamard matrix and writes them back with the pre-delayed
   input at ±0.5.
4. Sums the taps with two orthogonal, zero-sum sign rows, scaled by 1/√8, for
   the left and right tails. The rows were chosen for low tail correlation:
   under 0.02 at size 100 % and a 2 s decay, and up to about 0.15 with 1.8 dB
   of imbalance in small, short, heavily damped rooms.

`freeze` fades over 50 ms to a state where the input, damping, decay and
modulation are off, so the tank recirculates losslessly, and fades back the
same way. The output is (1 − `mix`) × dry + `mix` × wet. Size changes move the
lines by whole samples. Lines and rings are preallocated for the largest size
and pre-delay.

Limits: `decay_s` is the RT60 at DC, so with damping on the broadband decay is
shorter than the setting. Fractional modulated reads low-pass the loop, so full
modulation shortens the decay about 5 % at any rate. A steady full-scale tone
on a tank resonance with a 30 s decay builds up to about +33 dBFS at full mix
without modulation (+21 dBFS at full modulation), and a DC offset builds up
alike; full-scale noise peaks around +10 dBFS.

Tests check the dry mix bit for bit; a Schroeder-integrated decay (−15 to
−45 dB) within 5 % of the setting for four size and decay pairs with damping
and modulation off; high frequencies dying over 20 dB faster than low ones at
2 kHz damping; the stored tank energy held within 10⁻⁴ under freeze while noise
plays into it, with a 50 ms pre-delay; freeze and thaw edges with no sample step
over 1.5 times their neighbourhood's; the first reflection landing exactly at
the pre-delay plus 7.1 ms; tail correlation within ±0.1 and balance within
1 dB at three modulation and damping settings, and within ±0.2 and 3 dB in a
small damped room; non-finite input; bounded
output at a 30 s decay and the largest size; reset; and NaN controls. The
`reverb` golden fixture replays the network over 24 000 frames in a NumPy model
that mixes with SciPy's Hadamard matrix instead of the fast transform; Rust
matches within two Float32 epsilons.

## Transient shaper

`transient::TransientShaper` is the FX-09 stereo transient shaper. It uses the
differential-envelope technique of analogue transient designers (SPL's
Differential Envelope Technology): the gap between a fast and a slow envelope
of the same level marks an onset, and the gap between a long and a short
release marks a tail. The envelopes are the K-05 branching ballistics of
Giannoulis, Massberg and Reiss (JAES 60(6), 2012). Each sample it takes the
louder channel's level through an RMS detector (5 ms) and derives:

- **Onset**: how far a 1 ms attack, 150 ms release envelope of that level runs
  above a 25 ms attack envelope of the first one. The slow envelope releases
  instantly, so it drops with the fast one and onsets alone read above 0 dB.
- **Tail**: how far a 400 ms release envelope hangs above a 60 ms release one;
  both rise instantly, so a new hit never reads against the previous tail.

Each difference, in dB with a −120 dB floor, lies between 0 and a 12 dB cap, so
the gain `attack` × onset + `sustain` × tail (both −1…1) stays within ±24 dB.
`output_db` (clamped to ±24 dB) is added, the gain applies equally to both
channels, and the result is mixed as (1 − `mix`) × dry + `mix` × shaped. There
is no look-ahead, so the first millisecond of an onset is shaped late. The
5 ms level window ripples at twice a low tone's frequency, so steady bass
wobbles the gain slightly: at full attack and sustain a 40 Hz tone moves it by
up to about 0.22 dB (THD about −44 dB); at 200 Hz and above it stays within
0.05 dB.

Tests check:

- neutral controls and a dry mix, bit for bit;
- a steady 1 kHz tone held within 0.05 dB of unity at full attack and sustain,
  and a 40 Hz tone within 0.25 dB at 22.05, 48 and 192 kHz;
- on 200 Hz hits with an 80 ms decay, full attack moving the first 10 ms by at
  least ±9 dB while the tail stays within 0.1 dB, and full sustain moving the
  tail by at least ±5 dB while the first 5 ms stays within 0.5 dB;
- each detector reaching exactly its 12 dB cap, and −6 dB output trim scaling
  the output by exactly that;
- NaN and infinite input samples leaving the envelopes finite and recovering
  exactly after silence;
- reset and NaN controls.

The `transient` golden fixture replays the detectors in a NumPy model over
9600 frames of decaying hits; Rust matches within two Float32 epsilons.

## Multiband dynamics

`multiband::Multiband` is the FX-10 three-band compressor. Each channel is split
by two Linkwitz-Riley fourth-order crossovers (S. P. Lipshitz and J. Vanderkooy,
"In-Phase Crossover Network Design", JAES 34(11), 1986). An LR4 pair sums to
the all-pass (s² − √2 s + 1)/(s² + √2 s + 1). Each split therefore takes its
low side from two cascaded Butterworth state-variable low-passes (Q = 1/√2) and
its high side as that all-pass minus the low side. The high side equals the
LR4 high-pass, and the pair sums to the all-pass by construction, even while
the coefficients move:

- low = LR4 low-pass at `low_hz`, then the all-pass at `high_hz`;
- mid = the high side at `low_hz`, then the low side at `high_hz`;
- high = the high side at `low_hz`, then the high side at `high_hz`.

The bands sum to the product of the two all-passes, so the magnitude is flat
and only the phase turns.

Each band feeds its own `compressor::Compressor`:

- linked peak detection with a fixed 6 dB knee;
- per-band threshold, ratio, attack, release and makeup;
- the shared `mix` blends each band's gain toward unity, so the dry path keeps
  the same phase and parallel compression never combs.

The bands sum in low, mid, high order, then `output_db` (clamped to ±24 dB)
applies. A non-finite input sample is treated as silence. `low_hz` clamps to
20 Hz … 0.45 fs, and `high_hz` to `low_hz` … 0.45 fs. The crossovers glide
toward their targets in log frequency with a 20 ms time constant, snapping
within 0.01 %. Retuning moves the state-variable coefficients in place without
clearing state. A modulated all-pass is not exactly lossless. Without the
glide, a 10 ms ramp across the whole range swells the neutral sum by about
7 dB at 300 Hz. With it, even an instant jump swells it by at most 2 dB. `gain_reduction_db()` reports the three bands for meters.
`BandResponse::new(controls, fs)` prepares the four sections once, using the
crossovers the processor clamps to (`crossovers_hz()`); `magnitudes(hz)` gives
each band's settled crossover magnitude (squared Butterworth sections; the
high side's magnitude is the squared high-pass). `band_gain_db(controls, band,
reduction_db)` gives the gain that band applies for a given reduction, with the
compressor's 24 dB makeup cap, mix and the same output-trim handling, or `None`
for a non-finite makeup, which the processor would ignore. Editors
use both to draw the bands.

Tests check:

- neutral bands summing within 0.001 dB of flat from 30 Hz to 15 kHz at 44.1,
  48 and 96 kHz, and with crossed, out-of-range or NaN crossovers;
- +12 dB makeup on one band lifting its own range within 0.1 dB and the others
  within 0.15 dB;
- a loud 60 Hz tone reduced at least 15 dB in the low band while a quiet 10 kHz
  tone leaves the mid and high bands alone;
- zero mix matching the neutral crossover bit for bit;
- −6 dB output trim;
- instant full-range crossover jumps swelling a 60 Hz–6 kHz tone by at most
  2 dB;
- crossed crossovers meeting at the low one;
- NaN and infinite input samples matching silence bit for bit;
- reset, and NaN controls;
- `BandResponse` matching the RMS of tones at 60 Hz–11 kHz played through
  the crossover within 0.002, and using the crossovers clamped at 22.05 kHz;
- `band_gain_db` matching a settled 1 kHz tone with makeup, mix and output
  within 0.05 dB, and a 60 Hz tone with 30 dB makeup and a NaN trim within
  0.1 dB of the 24 dB cap.

The `multiband` golden fixture compares against a SciPy model (bilinear
`lfilter` sections rounded to Float32 after each, with the FX-04 compressor
model per band) over 4096 frames of programme plus a 70 Hz tone. Rust matches
within two Float32 epsilons.

## Oscillators

`oscillator::Oscillator` plays one `Shape`: `Sine`, `Saw` (rising, −1 to 1),
`Pulse { width }` (high for the first `width` of the cycle, clamped to
0.01–0.99) or `Triangle` (−1 at the cycle start, +1 at its middle).
`set_frequency` clamps the phase increment to 0–0.5 cycles per sample; a
non-finite frequency or rate, or a rate at or below zero, stops the phase.
`set_sync(Some(master_hz), …)` hard-syncs it to an internal master phase: each
time that phase wraps, the oscillator restarts its cycle at the exact
sub-sample time of the wrap. The master starts at phase 0 when sync is switched
on and on every `reset` or `retrigger`, so a synced voice lines up with a
master oscillator only if both start together.

`reset(phase_cycles)` starts a voice from silence and `retrigger(phase_cycles)`
jumps the phase of a sounding one. Both, the first sample after `new` and any
`set_shape` (pulse-width changes included) land as band-limited steps at the
next sample boundary rather than raw jumps. A non-finite phase counts as 0.

Band-limiting is event-based (V. Välimäki and A. Huovilainen, "Antialiasing
Oscillators in Subtractive Synthesis", IEEE Signal Processing Magazine,
2007; F. Esqueda, V. Välimäki and S. Bilbao, "Rounding Corners with BLAMP",
DAFx-16): every value step gets a two-point polyBLEP residual and every slope
change a polyBLAMP residual, spread over the samples on either side of the
event. Waveform breakpoints, sync resets and the jumps above go through the
same path, so sync needs no special waveform. Applying the residual before an event needs one
sample of output delay: `LATENCY_SAMPLES` = 1. The residuals act as a gentle
low-pass on the harmonics (−0.07 dB at 2.4 kHz for a saw at 48 kHz).

`Wavetable::new(cycles)` takes one or more single-cycle frames of equal
power-of-two length (8–16384 samples, finite) and builds one band-limited copy
per octave, a mipmap in the sense of D. C. Massie, "Wavetable Sampling
Synthesis", in *Applications of DSP to Audio and Acoustics* (Kluwer, 1998). A
radix-2 FFT (J. W. Cooley and J. W. Tukey, 1965) of each frame keeps harmonics
1 to size/2, size/4 … 1 and drops DC; each level is resynthesised at 16 samples
per kept harmonic (at least 256 samples), so a 2048-sample frame costs about
130 KiB across its eleven levels. Building allocates and runs off the audio
thread.

`WavetableOscillator` reads with the 4-point cubic Hermite (Catmull–Rom)
interpolator (O. Niemitalo, "Polynomial Interpolators for High-Quality
Resampling of Oversampled Audio", 2001). It picks the level whose harmonics
all stay at or below Nyquist and, over the top half of each octave, crossfades
towards the next level so brightness changes smoothly in a glide instead of
losing the top octave in one step. It blends the two frames on either side of
`set_position` (0–1, clamped; non-finite counts as 0) and has no latency.
Against ideal additive synthesis of the kept harmonics, a sweep from 22 Hz to
14 kHz in third-octave steps measures the worst interpolation and alias error
at −83 dB of the signal power for a saw table and −70 dB for a table with every
harmonic at full level (asserted below −80 and −66 dB). The worst case is the
top of an octave, where a level's highest harmonic has the least headroom.

`WhiteNoise` is a seeded xorshift32 uniform in (−1, 1]. `PinkNoise` filters it
with Paul Kellet's refined pink filter (six one-pole sections plus a direct
and a one-sample term, musicdsp.org) scaled by 0.11.

Tests check the amplitudes of the first five harmonics of each shape at 480 Hz
against the Fourier series (within 0.03 dB per harmonic number; this checks
gain, not band-limiting, because the aliases of a 100-sample period land on
the harmonics), aliases of a 2950 Hz tone against the naive waveform (saw
−26.5 vs −9.3 dB, square −28.1 vs −12.1 dB, triangle −47.4 vs −35.0 dB
relative to the fundamental; asserted as at least 12 dB lower, 10 dB for the
triangle), at least 6 dB fewer aliases under hard sync, absolute alias ceilings
that need the sync slope and post-sync edge corrections, sync at the
oscillator's own frequency changing nothing, band-limited shape, width and
retrigger jumps, the pulse mean (2·width − 1), a flat white spectrum and a
pink tilt of −18 dB over six octaves (each within 1.5 dB).

### Unison

`oscillator::unison::Unison` stacks up to `MAX_VOICES` = 8 copies of one
`Oscillator` shape. `voices_from_knob` maps a 0–1 knob to ⌊9·knob⌋ voices
(capped at 8; 0 means off). With N voices and detune D (0–1), the detune amount
is N·D³, and the voices sit at evenly spaced linear frequency offsets
1 + (k/(N − 1))·0.029731547·N·D³ for k = 1, 3, … N − 1 (even N) or 0, 2, …
N − 1 (odd N, which keeps a centre voice at the note). Each upward ratio r has a
downward partner at 1/r, so the stack stays centred in cents. At D = 0.45, four
voices sit at ±6.24 and ±18.66 cents.

Voices are equal in level, each (1 + 0.2(N − 1))/N, so in-phase voices at zero
detune sum to 1 + 0.2(N − 1) of a single voice; detuned voices beat, and their
power sum is lower. Stereo spread S (0–1) pans each voice with constant-sum
gains L = g(1 + S·side), R = g(1 − S·side). Sorted by pitch, the voices
alternate left and right, starting on the left. For odd N, the centre voice
stays centred and the others alternate around it, so the image stays balanced.
`set_settings` clamps its controls (non-finite values count as 0) and
ramps the per-voice gains linearly over `GAIN_RAMP_SAMPLES` = 64 samples, so
spread and voice-count changes do not click. Dropped voices keep their pitch
and fade out before they stop. Added voices start from silence through the
oscillator's band-limited onset and fade in, rather than resuming a stale phase.
Settings given before the first sample, after `reset`, or at a `retrigger`
apply at once. Voices start in phase on `retrigger`.

`Drift` gives each note a random tuning offset, applied to the note frequency
before the unison ratios so all voices of a note share it. It draws from a
32-bit linear congruential generator (multiplier 1664525, increment
1013904223; W. H. Press et al., *Numerical Recipes*, 2nd ed., 1992), keeps the
top 24 bits and returns a uniform offset in [−200·d, +200·d) cents for drift
amount d (0–1; `DEFAULT_DRIFT` = 0.015, or ±3 cents). The caller applies the
offset to the note frequency before the unison ratios. Share one generator
across notes so that successive notes continue one sequence.

Tests check:
- the knob steps;
- the four-voice offsets (within 0.01 cent);
- every count from 2 to 8 against the detune law, at D = 0.15, 0.45 and 1 (within 0.001 cent);
- partner symmetry;
- rendered voice pitches;
- spread ratios (L − R)/(L + R) = ±S (within 1e-4) and left/right alternation;
- the coherent stack gain for 1–8 voices (within 0.5 %);
- the power sum of detuned voices (within 5 %);
- a Kolmogorov–Smirnov test of 4096 drift draws at the 1 % level;
- drift range limits;
- re-enabled voices restarting from silence;
- outer-voice cents for 3, 7 and 8 voices;
- a pinned drift sequence, shared with the NumPy model;
- the gain ramp and voice fade-out;
- retriggering mid-fade.

A NumPy port of the polyBLEP oscillator and the unison law (`unison.py`)
matches the renders within 2 Float32 ε, including voice-count and spread changes mid-render.

`Unison` stacks any `Stackable` oscillator (shape, frequency, reset,
retrigger, process): `Unison::new(shape)` stacks the polyBLEP `Oscillator`, and
`Unison::stack(oscillators)` takes eight of any other kind, such as
`MinPhaseOscillator` or the synth's `Source`. The detune, spread, gain-ramp and
reset rules above apply to every kind.

### Minimum-phase BLEP oscillators

`MinPhaseOscillator` is a second, zero-latency oscillator whose edges are
minimum-phase band-limited steps (MinBLEP: E. Brandt, "Hard Sync Without
Aliasing", ICMC 2001), so the ringing of each edge follows it and nothing
rings before it. Its `MinPhaseShape`s are `Sine`, `Saw` (rising, −1 to 1), `Pulse`
(+1 then −1, 50 %), `QuarterPulse` and `EighthPulse` (DC-free 25 % and 12.5 %
pulses: +0.5/−1.5 and +0.25/−1.75, low for the last quarter or eighth of the
cycle, so harmonics 4, 8 … or 8, 16 … vanish), `FallingRamp` (falls from +1
to 0 over the first half-cycle, drops to −1 and rises back to 0; half-wave
symmetric, so only odd harmonics) and `Triangle` (as above). Every shape spans
2 peak to peak before edge overshoot. Phase 0 is our design origin for each
shape: `Sine` and `FallingRamp` start their cycle as described, `Saw` and
`Pulse` start half a cycle in (the saw rising through zero), `Triangle` a
quarter in (rising through zero), `QuarterPulse` three quarters in and
`EighthPulse` seven eighths in (each pulse on its falling edge). `Sine` has no
edges: it plays sin 2π(φ − τ·f/fs), the pure tone
delayed by the same group delay τ as the
other shapes (below), so mixed shapes stay in phase. Retriggers, shape changes
and frequency changes correct it through the same residuals; harmonics 2–32
sit below −120 dB.

`MinBlep::new()` builds the shared table once, off the audio thread
(256 KiB); oscillators hold it in an `Arc`. The design: a 128-sample
Kaiser-windowed sinc (J. F. Kaiser and R. W. Schafer, "On the Use of the
I0-Sinh Window for Spectrum Analysis", IEEE Trans. ASSP, 1980) with cutoff
0.52·fs and β = 9 at 128 phases per sample, made minimum-phase through the
folded real cepstrum of a 262 144-point FFT (A. V. Oppenheim and R. W. Schafer,
*Discrete-Time Signal Processing*, ch. 13), then integrated once for the step
table and twice for the ramp (slope-change) table. Lookups interpolate
linearly between phases. Every value step adds `step × (MinBLEP − 1)` and
every slope change `Δslope × (MinBLAMP − t + τ)` to a 256-slot ring over the
next 128 samples; both residuals end at zero. τ = `delay_samples()` ≈ 2.65 is
the filter's low-frequency group delay: the output subtracts τ × the current
slope, which is the delayed ramp a minimum-phase filter produces, so the ramp
residual need not run forever. Waveform breakpoints, `retrigger`, `set_shape`
and `set_frequency` (a slope change on ramps) all go through this path and keep
the next sample continuous. `reset` clears the ring and starts on the
waveform with no band-limited onset step (the amp envelope starts from 0), so
each reset note plays the same samples. `reset` and `retrigger` lead the phase
by τ samples (τ·f/fs cycles at the current frequency), so a note's first
sample sits on the requested phase rather than τ behind it; `FallingRamp`
takes no lead and sounds τ later. Set the frequency before resetting. A phase
that wraps to exactly 1 counts as 0.
`set_invert(true)` negates the output at once, so set it at note
start: switching it mid-note steps. Frequencies clamp to 0–0.5 cycles per
sample as above; each `set_frequency` that changes a ramp's slope costs one
128-sample residual, so per-sample pitch modulation roughly doubles or triples
the work per sample.

The step overshoots by 22 % of its height (a saw trough near −1.43) and the
ringing decays within the 128-sample table. Harmonics stay within 0.01 dB of
each shape's Fourier series up to 15 kHz at 48 kHz (−0.0004 dB at 21.6 kHz);
the response is −0.009 dB at Nyquist and more than 90 dB down from 0.5465·fs,
where a harmonic first folds below 20 kHz at 44.1 kHz.
Tests measure the strongest alias below 20 kHz relative to the fundamental
with a 4-term Blackman–Harris window (F. J. Harris, Proc. IEEE, 1978; floor
≈ −92 dB), skipping ±6 bins around each harmonic. Over notes 36–127 in
quarter-semitone steps every shape stays at that −92 dB floor at 44.1, 48 and
96 kHz. The test sweeps 30 pitches 3.07 semitones apart from note 127 plus
four pitches between semitones that fold a harmonic just below 20 kHz at
44.1 kHz, and asserts our design ceilings of −68, −75 and −83 dB. Other tests check DC and nulled harmonics below −90 dB, a straight
ramp up to each edge with the zero crossing within 4 samples after it,
retrigger continuity and settling, a phase that wraps to 1, invert, a centred
triangle through a frequency sweep, and parity with the NumPy model (`min_phase` fixture, within
2 float32 ε).

## Voices and MIDI

`voice` is MIDI-agnostic: plug-ins turn host note events into `voice::Event`
(note on, off and choke for a `Note { channel, key }`, pitch bend from −1 to 1,
controller values from 0 to 1, all notes off; map CC 120 and 123 to
`AllNotesOff`) and keep their own voice DSP. `Controllers` holds the bend
(scaled by a range of 0–48 semitones) and the 128 controller values; CC 64 at
0.5 or above is the sustain pedal and CC 121 resets bend and controllers.
Non-finite values count as 0, and a note-on with velocity 0 or below is a
note-off, since VST3 and CLAP hosts pass it through unchanged.

`VoiceAllocator::<N>` keys voices by channel and key. It assigns a note to the
voice already playing that note, then to an idle voice, then to the voice
released earliest, then to the one sustained earliest, and only then steals a
held voice by `Steal` policy: `Oldest`, `Quietest` (by a level the caller
supplies; NaN counts as silent), `Lowest` or `Highest` key, with the oldest
winning ties. Note-offs while sustain is down mark voices `Sustained` and
release them when the pedal lifts; `release_all` releases everything but
leaves the pedal state alone. `choke` frees a voice at once. The synth calls
`finished` when a released voice's tail ends; it returns false and changes
nothing if the voice has been reused, so a late call cannot end a new note.
Plug-ins that report `VoiceTerminated` send the voice's channel and key.

`MonoVoice` keeps a 16-key stack with last-note priority and each key's
velocity: releasing the current key returns to the most recent key still held,
and a 17th key drops the oldest. With legato on, overlapping notes report
`Legato` (change pitch, keep the envelope); otherwise they `Trigger`, and a
return to a held key uses that key's own velocity. Glide is `Off`, `Always`
(from the last played pitch) or `Legato` (only between overlapping notes). It
covers any interval in the set time, linearly in semitones, and each sample is
computed from the start and target in f64 so slow glides neither drift nor
jump at the end; an infinite time glides as slowly as the counter allows.
Mono ignores channels. `set_polyphony(n)` (1 to N) limits new notes to the first
n voices: idle, released and stolen voices are looked for there only, a key
that is already sounding above the limit keeps its voice, and notes above a
lowered limit play on until they end.

`BlockSplitter` makes events sample-accurate: `until(timing)` returns the
frames to render before applying an event at that offset, clamping late,
repeated or out-of-range timings, and `rest()` returns what is left of the
block. All of it runs without allocation.

## Modulation

`modulation::Envelope` is an ADSR with full-scale times: a stage that spans
0 to 1 takes exactly its time, and times run from 0 (instant) to 60 s
(non-finite times count as 0). `EnvelopeCurve::Linear` moves at a constant
rate, so a decay to a sustain of 0.5 takes half the decay time and a stage that
starts part-way keeps its slope. `Exponential` approaches a target past the
stage's end (1.3 for the attack, 0.001 beyond the sustain or zero for decay
and release), the analogue RC charge described by N. Redmon, "Envelope
generators—ADSR code" (EarLevel Engineering, 2013), with the coefficient
chosen so a full-scale stage lands in its time; shorter spans take time in
proportion to their log distance (a decay from 1 to 0.5 takes about 90% of the
decay time), and the stage stops exactly at its end level. Decay follows
sustain changes at the decay rate, so the held level glides rather than jumps;
with a sustain of 0 it ends the note when the level reaches 0, as a one-shot
AD envelope for drums. Note-on retriggers `FromZero` (restart at once; the
caller declicks, for example on a stolen voice), `FromCurrent` (attack from
the present level) or `Legato` (ignored while held, from the present level
after release). Note-off releases from wherever the level is.

`EnvelopeCurve::Normalised` makes every stage take its time, rounded up to
whole samples, whatever its start and end levels. With u the elapsed fraction
of the stage and k the curve constant (`set_curve_constant`, default 2, clamped
to 0.001–32), a stage from L₀ to L₁ follows L₁ + (L₀ − L₁)(e^(−ku) − e^(−k))/(1
− e^(−k)): the RC charge above rescaled so it lands on its end level at u = 1
instead of approaching a point past it. Small k tends to a straight line; large
k drops almost at once. The weight e^(−ku) is a running product, so `exp` runs
only when a stage starts or changes, and the stage snaps to its end level on
its last sample, so release ends at exactly 0. Note-on, note-off, stage changes
and curve switches start the stage from the present level. A change to the
running stage's time, target (sustain) or curve constant keeps both the level
and u, re-solving L₀ so the stage still ends at u = 1 on the new schedule; a
stage whose time is modulated every block therefore still lands. Once decay has
reached sustain, a sustain change glides there over the full decay time.
Re-sending unchanged settings every block changes nothing. `set_squared(true)`
makes `process` return the level squared (an amplitude law for VCA-style amp
envelopes, so a sustain of 0.5 sounds at 0.25) while `level` keeps the
unsquared value; it works with every curve.

`Lfo` is a bipolar source in −1 to 1: sine and triangle start at 0 rising,
ramps run from −1 up or from 1 down, square is high for the first half, and
sample-and-hold draws a value from a SplitMix64 hash of the seed and cycle
index. `Rate::Hz` runs free; `Rate::Beats` sets the cycle length in quarter
notes at the given tempo, and `align(position_beats)` locks the phase and cycle
index to the host transport, so a synced sample-and-hold replays the same
values for the same bars. The phase is f64 and rates clamp at half the sample
rate. The phase offset shifts every shape; `retrigger` restarts at the offset
for key-synced LFOs and moves to the next cycle index, so each note's
sample-and-hold draws a new value (`set_seed` gives each voice its own
sequence). Offset and shape changes apply at once:
change them at a retrigger or route the LFO through the matrix to smooth them.

Further shapes: `Ramp` rises from 0 through 1, wraps to −1 at half a cycle and
rises back to 0; `QuarterPulse` and `EighthPulse` are high for the first 25 %
and 12.5 % of the cycle and keep their DC bias (means −0.5 and −0.75);
`TriSaw` falls from 1 to 0, then from −1 to 0, which is half-wave symmetric
with no DC. `Random` draws a new point from the
same hash twice per cycle and moves linearly between them, so it is continuous
and replays under `align` like sample-and-hold. `Chaos` is the Lorenz system
(σ = 10, ρ = 28, β = 8/3; E. N. Lorenz, "Deterministic nonperiodic flow",
J. Atmos. Sci. 20, 1963) integrated by classic fourth-order Runge–Kutta at one
time unit per cycle, capped at 0.01 per sample (480 Hz at 48 kHz), with
0.05114·x as the output, clamped to ±1; the attractor's ±20 swing just reaches
the clamp. It
starts at (1, 1, 1) when the LFO is built and has no phase, so offsets,
`align`, `retrigger` and `set_seed` leave it alone; it advances only while
selected, unless `run_chaos_always` keeps it running under every shape. Every shape's value at phase 0 is its note-on point:
sine, triangle and ramp start at 0 rising, ramp-up at −1, ramp-down, square,
the pulses and tri-saw at 1.

The `modulation` golden fixture checks the normalised envelope (plain and
squared, retriggers from zero and from the present level) and the added shapes
against `tools/dsp-reference/modulation.py` within 2 Float32 ε.

`ModMatrix::<SOURCES, DESTINATIONS, ROUTES>` sums `amount × source` for each
route into its destination every sample. Amounts are clamped to ±1 and scaled
to a destination's range by the caller. Amount changes ramp linearly over the
smoothing time; reassigning or clearing a slot fades the old route out and the
new one in, each over that time, and with no smoothing the switch happens on
the same sample. Re-sending an unchanged route every block changes nothing. `set_source` ramps stepped inputs such as
controllers, velocity and macros; `write_source` takes audio-rate sources such
as envelopes and LFOs as they are. Use one matrix per voice for per-voice
modulation and one more for global sources, writing the global outputs into
each voice's matrix as sources. Non-finite values count as 0, out-of-range
routes are refused, and nothing allocates after construction.

Tests check stage times within one sample at 44.1, 48 and 96 kHz for both
curves, the exponential level at half the stage time against the closed form
(within 0.001), each retrigger mode, steps no larger than a stage's natural
slope through releases, retriggers and sustain changes, LFO values at each
quarter cycle, the period after 100 cycles for free and synced rates (within
1e−6), transport alignment, per-cycle holds that replay, the chaos state at
1 Hz after 0.325 s (x = 18.849 within 0.01) and its time scale against 2 Hz,
its independence from retriggers and seeds, and the matrix's sums, exact ramp
landings and fades without steps.

## Synth voice

`synth::Synth` is the voice engine of a two-part subtractive synthesizer. Each
note plays on a render unit with two parts; each part holds two `Unison`
stacks of `Source` oscillators feeding a stereo pair of `filter::Ladder`s, a
squared amp envelope and the part mix:

```text
part A: osc A1 ─┐                         ┌─ ladder L/R ─ amp A (g²) ─ mix A ─┐
        osc A2 ─┴─ sum A ─┬─ input A ─────┘                                   ├─ unit ─ fade ─ Σ units
part B: osc B1 ─┐         │ (own, both, none)                                 │
        osc B2 ─┴─ sum B ─┴─ input B ─── ladder L/R ─ amp B (g²) ─ mix B ─────┘
```

`Waveform` picks a `MinPhaseShape` (`Sine`, `Saw`, `Triangle`, `Pulse`,
`QuarterPulse`, `EighthPulse`, `FallingRamp`) or `Noise`, a seeded
`WhiteNoise` per unison voice at `NOISE_LEVEL` = 3.3385 × the oscillator level
(our design level: uniform within ±1.565 at full volume and centre pan). Each
oscillator has unison settings, a
transpose in semitones (octave, note and fine combined), a volume, a pan, a
start phase, a retrigger switch and an invert switch. Its gain into the part is
0.46875 × volume per channel at centre pan (our design level: a single
centred sine at full volume and mix peaks at 0.46875). Pan p (0 left, 1 right)
is constant-sum: L = 2(1 − p)·c and R = 2p·c, so a centred oscillator sits
6 dB below a hard-panned one. Levels, pan and mix are linear in their 0–1
controls, identical oscillators add coherently and both parts have the same
gain. With retrigger on, every note resets its stacks to the phase control
(`reset`, so a repeated note plays the same samples); with it off, a note
continues each oscillator from where its unit's last note left it.

Each part's `FilterPatch` routes its own sum, the sum of both parts or nothing
into the ladder (`FilterInput::Own`, `Both`, `None`); `tap: None` bypasses the
ladder. `FilterControl` offsets both filters: cutoff × 2^octaves, resonance as
the second of the two summed resonance controls (each 0–1) and keytracking
about the ladder's pivot, following the gliding pitch. The amp envelope is the
`Normalised` curve with `set_squared(true)` and `Retrigger::FromZero`: sustain
is set as g, so a sustain of 0.5 sounds at 0.25, every note's attack starts
from g = 0 and the output is exactly 0 once release ends. Velocity changes
nothing unless a modulation slot routes it.

Pitch is the key, or the glide position, plus the per-note drift, the bend and
the oscillator transpose, at `tuning_hz` for key 69 (default 440 Hz, clamped to
110–1760 Hz). `Synth` owns one `Drift` (seed 1); every note-on draws one value
from it, shared by all oscillators and unison voices of that note, and the
sequence continues across notes. Pitch, filter settings and envelope times are
control-rate: each unit refreshes them on its first sample and every
`CONTROL_SAMPLES` = 32 samples (0.67 ms at 48 kHz) after, before a pending
retrigger so each note's phase lead uses its own pitch, which keeps
per-sample frequency residuals off the minimum-phase oscillators. Gains, pan,
mix, the envelope and the glide position are per sample.

Voices: `polyphony` 2–16 allocates with `VoiceAllocator` (oldest first);
`polyphony` 1 is mono through `MonoVoice` (last-note priority). There are
`UNITS` = 32 render units for 16 voices. When a note starts on a voice whose
unit still sounds (a steal, a repeated key or a voice whose release is still
ringing), that unit fades out linearly over `STEAL_FADE_MS` = 20 ms (half
level at 10 ms, silent at 20 ms) and the note starts on a free unit; if all 32
units sound, the unit closest to the end of its fade is cut. `Choke` fades a
note the same way. With mono `legato` on, a note that overlaps a held key only
moves the pitch; the envelope continues. Separated notes, and legato off,
retrigger.

Glides are linear in semitones and take exactly `glide_ms`, whatever the
interval (`glide_ms(knob)` = 3000·knob⁵ ms, so 0.6 is 233.28 ms). Each starts
from the latest note's present pitch, so an interrupted glide continues from
where it was. `GlideMode::Slide` glides every note but the first after
construction, mono or poly, overlapping or not; `GlideMode::Normal` glides
only when the new note overlaps a held key (in mono, also when a release
returns to a held key). Legato never changes whether a note glides.

A note whose amp envelopes decay to silence while its key is held (a sustain
of 0) frees its voice at once, so its later note-off changes nothing. Reset
all controllers (CC 121) also lifts the sustain pedal. A mono choke of a held
key below the top removes it from the note stack. Switching between mono and
poly releases every note. Non-finite controls count
as 0 (tuning as 440 Hz, pan as centre), and `Synth::new` returns `None` for a
rate the ladder refuses. `Synth::new(rate, &table)` builds everything,
about 2 MiB for 32 units with eight voices per stack; after that, playing,
stealing, gliding and patch changes allocate nothing.

Tests restate our design numbers: a centred sine at volume 0.5 and mix 0.5
peaks at 0.1171875, and each control scales it linearly (within 0.1 %); pan
gains at 0, ¼, ¾ and 1, part B's gain and two identical oscillators adding to
2× (within 0.1 %); sustain levels of g² (within 0.1 %), the attack following
the squared curve (within 0.01 of full scale), exact zeros after release and
equal levels for every velocity. The voice tests check the 20 ms steal fade
(0.95 at 1 ms and 0.5 at 10 ms within 0.01, under 0.001 from 21 ms) with the
new note's attack from zero (within 5 % of g²), an earlier poly note playing on
within 0.1 dB, legato overlaps without a dip (within 0.1 dB) and separated
notes retriggering, slide and normal glides against the exact line at every
sample, landing on their last sample, interrupted glides, the glide law,
tuning, transpose and bend, the shared drift draw per note, filter routing
(silence from `None` within 1e-6, `Both` within 0.1 %), cutoff offset and
keytracking, retrigger phase and repeatability, every waveform, choke, the
sustain pedal, all notes off, polyphony limits with steal fades and unit
reuse, mode switches and non-finite controls.

### Synth modulation

Each unit has two mod envelopes (`Normalised`, unsquared, from zero, released
with the amp envelopes), two LFOs (`modulation::Lfo`, retriggered at every
note) and a `ModMatrix` of 9 sources, 25 destinations and 16 routes:

| Owner | Source | Routes |
| --- | --- | --- |
| `mod_envelopes[k]` | envelope k, 0–1 | 2 |
| `lfos[k]` | 0.5·(gain·shape + offset) | 2 |
| `mod_slots[m]` (4) | `Velocity` (0–1), `ModWheel` (CC 1, 0–1), `KeyTrack` ((key − 60)/60), `AmpEnvelope(part)` (g²), `ModEnvelope(k)`, `Lfo(k)` | 2 each |

Each route has a destination and an amount (−1 to 1, non-finite as 0).
Destinations are `Volume`, `Pitch`, `Phase`, `Pan`, `Cutoff`, `Resonance` and
`Mix` for part `A`, `B` or `Both`, plus `LfoRate(k)` and `LfoGain(k)`. Routes
to one destination add, and `Both` adds to each part. Each part's sum is then
clamped to ±1 unit. One unit of modulation is our design range:

| Destination | Unit | Applied |
| --- | --- | --- |
| Volume | +1 | to both oscillator volumes of the part, then clamped to 0–1 |
| Pitch | +120 semitones | to every oscillator of the part |
| Phase | +1 cycle | to the retrigger phase, sampled on the note's first sample |
| Pan | +1 | to both oscillator pans, then clamped to 0–1 |
| Cutoff | +10 octaves | to the part's cutoff before keytracking |
| Resonance | +1 | to the part's resonance control, then clamped to 0–1 |
| Mix | +1 | to the part mix, then clamped to 0–1 |
| LFO rate | +12 octaves | Hz × 2^(12m), or beats ÷ 2^(12m) |
| LFO gain | +2 | to the LFO gain, then clamped to 0–1 |

An LFO's `Rate` is `Hz` or `Beats` at `Synth::set_tempo` (default 120 BPM).
Its `gain` (0–1) and `offset` (−1 to 1) give the source 0.5·(gain·shape +
offset), so at full gain a bipolar shape moves its route by ±0.5 of the amount.
A `free` LFO is one engine-wide oscillator that never retriggers, so every note
hears the same phase; rate routes do not reach it, gain routes do. A chaos LFO
always plays from the engine-wide oscillator, free or not, while the note's own
LFO keeps counting its phase (a free LFO's note phase pauses). That oscillator's
Lorenz state advances on every sample whatever the shape, so the trajectory
runs on from `Synth::new` or `reset` across every note and shape change.

On every sample a unit runs its amp envelopes, mod envelopes and LFOs, writes
them into the matrix and reads the destinations. Volume, pan and mix use them on
the same sample. Pitch, cutoff, resonance, envelope times and LFO rates take
them at the 32-sample control rate. LFO gain and rate routes take the previous
sample's value, because the LFO is itself a source. At note start the matrix
is read once with the envelopes and LFOs at zero, so routes from velocity, the
mod wheel and the key reach the LFO gain, the LFO rate and the retrigger phase
from the first sample. Amounts that a patch change alters glide over
`MOD_SMOOTHING_MS` = 5 ms, and so does the mod wheel on sounding notes. A new
note starts with every amount settled and takes the wheel, velocity and key at
once. Mono legato steps `KeyTrack` to the new key while the pitch glides.
Routes from unknown sources or to unknown destinations (an envelope, LFO or
part index past the end) are ignored. Without any routes the voice renders
exactly as it does without modulation.

Modulation tests check the following, each against a design number:

- Pitch routes give 120 semitones per unit on their own part only, or on both.
- `KeyTrack` at −0.5 holds every key at middle C, within 1 %.
- Velocity and volume add to the volume knob and clamp at 1, within 0.1 %.
- A mod envelope settles on its unsquared sustain, within 0.2 %.
- Part A's squared amp envelope drives part B's volume.
- A square LFO swings the pan for each gain and offset, from a retriggered
  start, within 0.02.
- Beat rates follow the tempo, and a rate route of 1/12 doubles the rate.
- A gain route of −1 silences the LFO, and +0.125 adds 0.25 to its gain.
- A free LFO keeps one phase for notes started later, and a chaos LFO plays
  the same free-running trajectory whether free or not, including after a late
  switch to chaos. A held note's LFO keeps its phase through a chaos round trip
  and resumes its own phase when Free is switched off.
- Phase, cutoff, resonance, mix and pan routes render identically, within 1e-6,
  to the knob turned by the same amount.
- The mod wheel reaches half the route in 2.5 ms and all of it by 5 ms. A new
  note takes the wheel at once, and CC 121 returns it to zero.
- A note starts with its velocity-driven LFO gain and rate routes already
  applied to the retrigger phase.
- Unknown routes change nothing, an amount of 4 acts as 1, and summed routes
  stop at one unit.
- Non-finite modulation settings stay finite.

The `synth` golden fixture plays eight scripted performances against
`tools/dsp-reference/synth.py` within 2 Float32 ε:

1. A poly pad with noise and routing to both filters.
2. A mono slide with steals.
3. Mono legato with bend and the sustain pedal.
4. A two-voice slide with chokes, repeated keys, keytracking, five ladder taps
   and the bypass.
5. Plucks that free their voices.
6. A poly pad with both mod envelopes, a ramp LFO at a Hz rate and a triangle
   LFO at a beat rate, plus velocity, mod-wheel, amp-envelope and key-track
   slots across every destination kind.
7. Mono legato with free sample-and-hold and chaos LFOs, mod-wheel and CC 121
   changes, and LFO gain routes.
8. Four-voice plucks with square and ramp-down LFOs, phase and LFO-rate routes,
   and invalid slots.

### Synth master effects

`synth::effects::Effects` runs the synth's stereo output through a fixed chain:
distortion, phaser, chorus, tilt EQ, reverb, delay, compressor and main volume.
Part mix sits before the chain and main volume after the compressor. Each
effect has an on switch that fades its output over 10 ms. Once faded out, the
effect resets and is skipped, so it restarts from silence. With every effect
off, the chain is a 56-sample delay times the main volume. That delay is the
distortion's 4× oversampler latency, which `Effects::latency` reports whether
distortion is on or off.

| Effect | Our design numbers |
| --- | --- |
| Distortion | Five kinds run inside a 4× `oversample::Oversampler`, with a linear dry/wet crossfade against the delayed dry signal. Overdrive is K·tanh(g·x), where (g, K) at amounts 0, 0.25, 0.5, 0.75 and 1 is (0.40, 0.705), (1.25, 0.495), (5.4, 0.366), (9.83, 0.3437) and (17.9, 0.323). Values between knots are interpolated geometrically. FoldBack is sin(G·x), with G = 3.6945^a. At full amount, a unit sine's fundamental falls 19 dB. Clip is a hard clip at 1, 0.95, 0.383, 0.3517 and 0.323 over the same knots. Decimate samples and holds at 87.4 kHz·4012^(−a). Amount 0 still holds at 87.4 kHz, so it is not transparent: the hold alone droops about 0.8 dB at 20 kHz. BitCrush rounds to 2^e, where e runs linearly −15 → −3 → −1 over amounts 0 → 0.5 → 1. Above 0.5, the rounding moves toward truncation. |
| Phaser | Two identical instances in series, so with the LFO still the response is M(z)². Each instance high-passes its input with a 40 Hz one-pole, adds feedback Fb = 0.9·knob (±0.95 knob) times the last all-pass output, and runs six first-order all-passes H = (z⁻¹ − a)/(1 − a·z⁻¹) twice per host sample, each in normalized lattice form (y = c·s − a·x, s′ = c·x + a·s, c = √(1 − a²)) so a fast-moving pole cannot pump energy into the loop, on the held input, keeping the second output. The six sections form three pairs at pitch pᵢ = p + spread·(i − 1), with p = 3·centre − 1 plus 0.2·gain·lfo, frequency 13.75 Hz·2^(10·pᵢ), and a = exp(−2π·fᵢ/(2·fs)). Pitch is clamped between 0 (13.75 Hz) and the host rate (a = e^−π), so with spread and LFO gain at 0, centres below 1/3 sound alike. With wet amount D and width W, an instance outputs (1 − D/2)·x + (1 − |Fb|/2)(1 − D/2)(D/2)·[(1 + W)·AP_same + (1 − W)·AP_other]. A sine LFO drives both channels; the right one is offset by 0 to 0.5 cycles. |
| Chorus | Tap delay D = 1–40 ms. The tap centres 0.118 ms below D and swings by ±21.34·depth⁴ ms whatever D is, so the swing is in milliseconds rather than a fraction of D. The swing is cut symmetrically so the tap never drops below 0.381 ms. The right LFO leads the left by a quarter cycle. Dual adds a second tap on the same law at 1.5·D, half a cycle away, and averages the two taps. Feedback (±0.95) recirculates the first tap. Changes to D follow a 30 ms one-pole. |
| Tilt EQ | Bass and treble shelves have their midpoints at 2.4 × the bass corner and the treble corner ÷ 2.4. One-pole mode uses bilinear first-order shelves of the full gain G, then trims by −0.4·G per shelf, which gives +0.6G / −0.4G. Two-pole mode uses `StateVariable` shelves of 2G (Q = 1/√2) and trims by −G, which gives ±G. |
| Reverb | A damped-comb and all-pass network after Schroeder (1962) and Moorer (1979). Non-finite input samples become 0 on both the dry and wet paths. The wet feed alone is clamped to ±10³⁰, and the mono input (L + R)·0.0075 passes through a predelay of 0–200 ms. Every predelay, comb and diffuser write is flushed of subnormals. Each channel has eight parallel combs and four series Freeverb-style diffusers (g = 0.5): each outputs the stored sample minus its input and stores the input plus half the stored sample. Unlike a true all-pass, this colours the tail, which the renders show. Comb k starts from the first prime at or above 700 + 150k, and all-pass k from 250 + 175k. Odd-index left lines and even-index right lines are lengthened by 1/14 (combs) or 1/5 (all-passes). All lengths scale by fs/44.1 kHz. Comb feedback is 1.1646668 − 0.19444445/(size + 1/6), so size 0 gives about −0.002 and size 1 gives 0.998. The comb RT60s then run from 0.03 s to about 100 s. Each comb has a one-pole damping filter with coefficient 0.416·damping. Width is a mid/side mix. The dry gain is q = r(1.613419 − 0.17255r − 0.4413r²), with r = 1 − mix, and the wet gain is 1 − q. At mixes up to 2.6466 %, where q first reaches 1, the output is exactly dry. |
| Delay | Left and right lines carry their own times (1–3000 ms). A time change follows a 50 ms one-pole, moving at most one sample per sample, and a delay that was switched off jumps straight to its new time. Each repeat is scaled by 0.97·feedback. A one-pole low cut and high cut sit inside the loop; high cuts at 20 kHz or above are bypassed. Smear blends each return toward two Schroeder all-passes (9.7 and 13.3 ms, g = 0.7), so the first arrival keeps its time. Ping-pong feeds the left line (1 + s)/2·L + s/2·R and the right line (1 − s)/2·R, each plus the other line's return, where s is spread; spread does nothing without ping-pong. The wet signal has mid/side width, dry gain 1 − m and wet gain m^2.2. |
| Compressor | Feed-forward, using `dynamics` blocks. A 3 ms detector smooths the mean power of the two channels, so a sine reads 3.01 dB below its peak. The hard knee sits at threshold + 3.01 dB (a sine peak at threshold + 6.02 dB), with slope 1/ratio. Ballistics use the knob times minus 4 ms of detector lag. Makeup is 20·log10(1 + 0.003·R²) dB, where R = −max(threshold, −30 dB)·(1 − 1/ratio) is the full-scale reduction, so makeup holds at +11.24 dB (at 100:1) below −30 dB. |

The tests in `effects_tests.rs` check each block against our design numbers:

- Overdrive follows its tanh at each knot within 0.013. A full-scale 110 Hz
  sine changes THD by more than 1 dB when the input level halves. Main volume
  scales the output exactly.
- Clip tops sit within 0.005 of 0.383 and 0.323.
- Decimate images fall within 1 % of hold rate − 110 Hz at 11.02 and 1.377 kHz.
- FoldBack at full amount puts the fundamental 19 ± 1 dB down, below H3.
- BitCrush gives 26 ± 2 dB SNR at full scale and 9 dB less at −12 dB. Full
  amount gives a negative offset.
- Every distortion kind peaks at the reported latency.
- Half dry/wet halves the harmonic products within 10 %.
- At spread 0.5, the phaser's main notch falls within 5 % of 141, 463, 1998 and
  7450 Hz for centres 0.25 to 1, and within 11 % of 70 Hz at centre 0. At
  spread 0, the notches land within 2 % of 129, 445 and 1717 Hz, and at spread
  0.25 within 2 % of 70, 457 and 3732 Hz. Centres 0 and 0.3 give identical
  responses.
- At 50 % wet, the phaser's notches are 16 ± 3 dB deep. Feedback 0.9 raises a
  12 ± 2 dB peak. A dry phaser passes the input on time and bit for bit.
  Width 1 keeps a one-sided input on its side and width 0 shares it.
- The phaser's pitch law, pole clamps and two-octave-per-unit LFO depth hit
  their exact values. Swept at 40 Hz with full LFO gain and +95 % feedback, a
  unit 440 Hz sine stays below 8.
- Chorus taps land 0.118 ms below D within 0.05 ms. The swing law meets the
  listed minimum and maximum taps within 0.01 ms at ten delay and depth
  pairs. At depth 0.5, a rendered tap swings 19.05–21.72 ms within 0.1 ms, and
  the right channel leads by a quarter cycle. The dual tap lands at 30.63 ms
  and the feedback tap at 40.76 ms, each within 0.05 ms.
- With zero gains, the tilt EQ is flat within 0.1 dB.
- A one-pole bass tilt of +15 dB at 110 Hz gives +9 dB at 31.5 Hz and
  −5.4 dB at 4 kHz, each within 1 dB. Its midpoint lies within 15 % of 260 Hz.
  At +7.5 dB, the span is 7 ± 1 dB. Treble mirrors bass. Two-pole mode gives
  +15 / −14.5 dB.
- Reverb onsets come at 16 and 116 ms within 0.5 ms. RT60 holds within 10 %
  at four sizes.
- At full size and 8 kHz, the energy drop from the second to the eighth second
  gives an RT60 of 90 s within 20 %.
- Sustained Float32-maximum input, wet or dry, leaves the output finite, and a
  NaN reaching the reverb leaves its later tail finite.
- Undamped reverb bands below 300 Hz and above 4 kHz decay within 5 % of each
  other. Each damping step of 0.5 cuts the decay above 4 kHz by more than 40 %,
  while the band below 300 Hz stays within 15 %. The band above 4 kHz decays in
  0.76 and 0.43 s at damping 0.5 and 1, each within 10 %.
- Width 1 decorrelates the reverb channels below 0.03, and width 0 gives mono.
- Over 2 s, a noise burst's reverb energy is −12.9, −6.5 and +5.3 dB re the
  dry burst at sizes 0, 0.5 and 1, each within 0.5 dB. An input with L = −R
  produces no reverb, and mix 0 passes the input sample for sample.
- One active channel reads 3 dB below the same sine on both channels in the
  compressor's detector.
- The comb and all-pass lengths at 48 kHz match the listed prime series. The
  feedback, damping, dry-gain and predelay laws hit their end values, and the
  dry gain never rises as the mix opens. A [1, 1] impulse first arrives on the
  left 762 samples after the chain latency, at 0.015.
- Delay echoes land within 1 ms. Each repeat drops 6.3 ± 0.5 dB at feedback 0.5
  and 1.2 ± 0.2 dB at 0.9.
- Ping-pong times are within 1 ms, and its first echo is 6 ± 0.5 dB down.
- Ping-pong spread splits the input exactly as designed. With a hard-left
  input, the left echo is 0.5, 0.75 and 1 of the plain echo within 0.2 dB at
  spread 0, 0.5 and 1. Nothing reaches the right line except through
  feedback, one repeat later at 0.97·feedback.
- With a 1.3 kHz high cut, each repeat has a smaller share of energy above
  4 kHz.
- At 50 % wet, echoes sit 13.3 ± 0.3 dB down. Width 0 gives L = R.
- Smear keeps the onset and spreads the echo.
- The compressor gives +4.48 ± 0.2 dB below the −14.1 dB knee and a slope of
  0.25 ± 0.02 above it. At 100:1, the makeup is 6.8 ± 0.3 dB, and it holds at
  11.24 dB for thresholds below −30 dB.
- Attack 10 and 50 ms and release 100 ms give 1/e times of 12, 50 and 88 ms,
  each within 20 %. The minimum is 4.5 ± 2 ms.
- Switching an effect fades it out over 10 ms. Switching it back on starts from
  silence. Switching the tilt slope starts the new filters from silence.
- Non-finite controls keep the output finite, and non-finite input samples
  are treated as silence.
- Subnormal results of the main volume are flushed to zero.
- The chain runs at 8, 44.1, 96 and 192 kHz and refuses rates below 8 kHz.

The `synth_effects` golden fixture runs 19 cases against
`tools/dsp-reference/synth_effects.py` within 2 Float32 ε. It covers each
distortion kind, two settings for every other effect, and the full chain.
`realtime.rs` checks that the chain allocates nothing while effects switch and
every control moves.

These differences from the private behaviour specs are recorded for INS-01f:

- The phaser's offset shifts the right LFO's phase by up to half a cycle, and
  its LFO rate is in hertz.
- The two phaser instances run back to back, so a dry phaser adds no delay.
- Phaser feedback also runs negative, an extension. The output scale uses
  |Fb|, so inverted feedback cannot boost more than the positive side.
- Distortion latency is 56 samples rather than about one.
- The compressor's release map is linear, while the measurements suggest it
  flattens above 100 ms.
- Compressor makeup follows its knobs without smoothing. The threshold reaches
  −60 dB, with the makeup held at its −30 dB value below that.
- The reverb accepts up to 200 ms of predelay, but Poly's knob keeps its 0–180 ms
  range so that saved automation keeps its meaning.
- The delay structure is our own, so only the measured echo timing, level and
  decorrelation are targets.

## Drum voices

`drums::Kit` holds eight one-shot voices: kick, snare, clap, closed hat, open
hat and low, mid and high toms. `Kit::new` accepts 8–768 kHz and returns
`None` otherwise. `Drum::from_note` follows the General MIDI
Level 1 percussion key map (MIDI Manufacturers Association, 1991): 35/36 kick,
38/40 snare, 39 clap, 42/44 closed hat, 46 open hat, 41/43, 45/47 and 48/50
toms; other keys return `None`. Each voice takes `Settings { level,
tune_semitones, decay_ms, tone }`. Tune is clamped to ±24 semitones, decay to
1 ms–4 s, tone to 0–1 and level to 0–4; infinities clamp to the matching end
and NaN counts as the bottom of the range (0 for tune). Velocity scales a hit
linearly (clamped to 0–1). Every amplitude is the one-shot exponential
`modulation::Envelope` (instant attack, sustain 0), so a voice ends exactly at
its decay time, and `Kit::choke` releases it over `CHOKE_MS` (5 ms). The clap
fades through a separate gate envelope, so a choke during its bursts fades
too.

The voices follow the circuit structure in the Roland TR-808 Service Notes
(1981) as analysed by K. J. Werner, J. S. Abel and J. O. Smith, "A
Physically-Informed, Circuit-Bendable, Digital Model of the Roland TR-808 Bass
Drum Circuit" (DAFx-14) and "The TR-808 Cymbal: a Physically-Informed,
Circuit-Bendable, Digital Model" (ICMC 2014), and the subtractive recipes in
G. Reid's *Synth Secrets* drum articles (Sound On Sound, 2002). They are
simplified behavioural models, not circuit simulations:

- **Kick and toms** (`Membrane`): a sine whose frequency falls from 3.5× (kick,
  30 ms time constant) or 1.6× (toms, 60 ms) of its base exponentially in
  linear frequency, f(t) = f₀(1 + (r − 1)e^(−t/τ)). Bases are 50 Hz (kick) and
  80, 120 and 180 Hz (toms). Tone adds a seeded white-noise click with its own
  5 ms (kick, up to full scale) or 8 ms (toms, up to 0.25) envelope; the voice
  lasts until both the body and the click have ended.
- **Snare**: two sine modes at 185 and 330 Hz (the two bridged-T resonators)
  mixed 0.6 : 0.36 with 60% and 40% of the decay time, plus seeded white noise
  through a 1.8 kHz Butterworth high-pass state-variable filter on the full
  decay. Tune moves the modes and the noise corner together; tone (snappy)
  trades body (1 − 0.5·tone) for noise (0.1 + 0.6·tone).
- **Hats**: six band-limited square oscillators at 205.3, 304.4, 369.6, 522.7,
  540 and 800 Hz (scaled by tune) from fixed start phases, averaged, then a
  band-pass state-variable filter (Q 1.2) at 4 kHz·3^tone and a Butterworth
  high-pass at 0.6 of that centre (both capped at 0.4 of the sample rate).
  Each hat has its own oscillator bank. A closed-hat hit chokes the open hat;
  an open-hat hit leaves a ringing closed hat alone.
- **Clap**: seeded white noise through a 1.1 kHz band-pass (Q 1.4), gated by
  three bursts spaced 4 + 12·tone ms apart, each decaying with a time constant
  of 0.3 of the spacing, and then the decay-time tail.

Each voice with noise draws from its own xorshift stream, seeded from the kit
seed and the voice, and advances it only while it sounds, so a voice's output
depends only on its own hits and the seed; `reset` reseeds every stream.
Sines restart at phase 0 on every hit. Hat oscillators restart and filters
clear only when a hit finds the voice silent, so a retriggered hat or noise
voice continues without a step. Nothing allocates after construction.

Tests check the GM map, the kick's instantaneous frequency from zero
crossings against the sweep law (within 2%) and its settled pitch (within
0.05 Hz), equal-tempered tuning (within 0.1 cent), every voice ending within
two samples of its decay time (plus the three clap bursts), a snare mode
reaching −20 dB at the closed-form third of its decay (within 0.5 dB), the
spectral-centroid order kick < tom < 400 Hz, clap 0.9–2.5 kHz, snare 3–9 kHz
and hat 5–12 kHz with tone at least doubling the kick's onset centroid and
raising the snare's and hat's by 1.5×, the hat choke landing within the choke
time while the reverse leaves the closed hat bit-identical, every voice's
choke fading (no step up, energy halved by its third quarter) and ending
within the choke time at three points in its sound, a click that
outlasts a 2 ms decay, per-voice determinism across busy and quiet kits,
bit-exact replay after `reset`, linear velocity (within 1e−6), the clamping of
infinities and NaN, and finite, bounded, audible voices for hostile settings at
8, 48 and 768 kHz. `drums_parity.rs` compares seventeen 12 000-frame sequences
of hits, chokes and settings changes (including a clap choked mid-burst, a clap
retriggered in its tail, ±24-semitone tuning, a 2 ms kick and settings changed
while voices sound) with the NumPy reference within two Float32 epsilons. The
fixture runs at 48 kHz, where no filter reaches its sample-rate cap.

## FM operators

`fm::Synth<VOICES>` is a polyphonic four-operator FM voice bank. Each operator
is a sine read with phase modulation, y = g·e(t)·sin(2πφ + m), the form of
J. M. Chowning, "The Synthesis of Complex Audio Spectra by Means of Frequency
Modulation" (JAES 21(7), 1973). One modulator with output level L gives the
index I = 4π·L (`MAX_INDEX`), so the spectrum of a carrier at f_c is lines at
f_c ± k·f_m with amplitudes |J_k(I)| (Abramowitz and Stegun, 9.1.10). Operator
4 (index 3) also modulates itself through a one-sample feedback path: its phase
offset is β·(y[n−1] + y[n−2])/2 with β = π·feedback (`MAX_FEEDBACK`). The single
feedback FM loop follows N. Tomisawa, US patent 4,249,447 (1981); averaging the
last two outputs is a two-tap low-pass that stops the loop from hunting (a
period-two oscillation at Nyquist) at high β.

`ALGORITHMS` holds eight routings. Operators run from 4 down to 1 in every
sample, so a modulator always feeds a lower-numbered operator with no delay.
Carriers are summed and divided by their count.

| # | Routing | Carriers |
| - | ------- | -------- |
| 1 | 4→3→2→1 | 1 |
| 2 | (3 + 4)→2→1 | 1 |
| 3 | (3→2 + 4)→1 | 1 |
| 4 | (4→3 + 2)→1 | 1 |
| 5 | 2→1, 4→3 | 1, 3 |
| 6 | 4→1, 4→2, 4→3 | 1, 2, 3 |
| 7 | 4→3 | 1, 2, 3 |
| 8 | none | 1, 2, 3, 4 |

Each `OperatorSettings` gives ratio (0.5–32 × the key) or fixed frequency (1 Hz
to 20 kHz), detune (±100 cents), level (0–1), velocity sensitivity s (gain
1 − s·(1 − velocity)) and its own `modulation::Envelope` ADSR (exponential
segments, retriggered from the current level, stages up to 20 s). Pitch bend
(±48 semitones) moves ratio operators only. Increments are capped at half a
cycle per sample. Out-of-range values clamp, and NaN counts as the bottom of
the range (0 for detune and bend). Voices come from `voice::VoiceAllocator`
(oldest stolen); a stolen or retriggered voice keeps its phases, while a voice
that has gone silent restarts every phase and the feedback history at zero.
A voice sounds while any carrier's envelope is active, and a released voice
returns to the allocator once it is silent. A note-on with velocity 0, NaN or
infinity is a note-off, and `Synth::choke` frees a note's voice and silences it
at once, even while the sustain pedal holds it. `Synth::new` accepts 8–768 kHz. Nothing allocates after
construction.

Tests check Bessel sideband levels for one carrier–modulator pair at indices
0.5, 1, 2 and 3 (every line above −40 dB within 0.1 dB, by a one-bin DFT over
one second), a pure carrier at index 0, every algorithm sample by sample
against an independent renderer of its routing table (within 1e−5), each
carrier's level alone, maximum feedback staying within its level and below
1e−4 at Nyquist at 44.1, 48 and 96 kHz, harmonic distortion rising with
feedback, every algorithm staying finite and bounded at full index and feedback
with 32× ratios on the top keys, the attack peak within one sample of its time
and decay and release ending within the last 15% of theirs, independent
operator envelopes, ratio, fixed and detuned frequencies (within 1e−3 of the
expected line), bend on ratio but not fixed operators, velocity scaling (within
1e−5), oldest-voice stealing, release and sustain-pedal handling, replay after
silence and after `reset`, and clamping of hostile settings. `fm_parity.rs`
compares seventeen 9600-frame sequences (each algorithm, maximum feedback,
chords with velocity, bends, fixed and detuned operators, stealing beyond four
voices, the sustain pedal, a patch change while notes sound and out-of-range
settings) with the NumPy reference within two Float32 epsilons.

## Plucked strings

`strings::PluckedString` is one extended Karplus-Strong string (K. Karplus and
A. Strong, "Digital Synthesis of Plucked-String and Drum Timbres", and D. A.
Jaffe and J. O. Smith, "Extensions of the Karplus-Strong Plucked-String
Algorithm", both *Computer Music Journal* 7(2), 1983). `new` accepts 8–768 kHz
and returns `None` otherwise; it allocates a loop line for 20 Hz and a
pick comb of half that, and nothing allocates afterwards. `pluck(frequency_hz,
velocity)` clamps the note to 20 Hz … rate/12 (a period of at least 12
samples) and velocity to 0–1, and adds a new excitation to whatever the string
holds. `restrike(frequency_hz, velocity)` plucks a string that is still
sounding the way a pick that stops it does: the old note rings out through a
copy of the loop filters under a raised-cosine fade one old loop length long,
while the loop reads silence for one new loop length, so the new note starts
from a clean string without a click, and the noise stream carries on. A
restrike within that silent stretch keeps the fading tails and restarts the
silence; the loop stays silent until it has as many samples since the restrike
as its current length, so a longer loop chosen afterwards never reads the old
note. Two tail slots hold fading notes; a third restrike within one fade
replaces the one nearest its end. A restrike, like a pluck, restarts a burst
still playing, which cuts it short by up to its own level. On a
silent string it is a plain `pluck`. `release` switches the decay to the release time; `is_active` turns
false once the output has stayed under 1e−6 for two loop lengths plus 128
samples, after which `process` returns 0 without touching state.

The loop is an integer delay, then a one-pole loss filter
b/(1 − p z⁻¹) (V. Välimäki et al., "Physical Modeling of Plucked String
Instruments with Application to Real-Time Sound Synthesis", *JAES* 44(5),
1996), then four identical first-order dispersion all-passes (S. A. Van Duyne
and J. O. Smith, "A Simplified Approach to Modeling Dispersion Caused by
Stiffness in Strings and Plates", ICMC 1994), then a first-order tuning
all-pass. `LoopDesign` sets each from `Settings`:

- **Decay** (`decay_s`, 0.02–30 s, T60 of the fundamental). The per-pass loss
  at f₀ is g = 10^(−3/(f₀·T60)) and b scales the filter so |H(f₀)| = g
  exactly, so damping never changes the fundamental's decay.
- **Damping** (0–1) puts the loss pole at p = e^(−8ω₀/damping), a corner
  8/damping harmonics above the note, so higher partials lose more per pass
  and the same setting sounds the same at every rate and, below the cap, in
  every octave.
  p is then capped so the loop's DC gain is at most √g: DC never outlasts
  twice the decay, so a leaked offset dies away and the voice goes idle. The
  cap binds once f₀·T60 passes about 450 at full damping (about 220 Hz for a
  2 s decay); above that, damping weakens and the decay wins.
- **Dispersion** (0–1) puts the all-pass corner (1 + a)/√(−a) at 4/dispersion
  harmonics of the note, so the stretch is the same in every octave; at 110 Hz
  the eighth partial sits 10, 62 and 175 cents sharp at 0.25, 0.5 and 1. The
  coefficient is limited so the four stages delay DC by at most a quarter
  period.
- **Tuning.** The phase delays of the loss filter and the dispersion stages at
  f₀ are subtracted from the period, the remainder is split into an integer
  delay and a fraction d in [0.5, 1.5), and the tuning all-pass gets the exact
  coefficient a = sin(ω₀(1 − d)/2)/sin(ω₀(1 + d)/2) for phase delay d at ω₀
  rather than the low-frequency (1 − d)/(1 + d).
- **Excitation.** A burst one period long mixes a sin² pulse with seeded
  white noise by `noise`, passes the pick-direction low-pass
  (1 − q)/(1 − q z⁻¹) with q = e^(−4ω₀/`pick_direction`) (a corner
  4/`pick_direction` harmonics above the note), and the pick-position comb
  1 − z^(−round(βP)) with β = `pick_position` (0.02–0.5), which removes DC and
  notches every harmonic near a multiple of 1/β. The comb delay is latched at
  each pluck, so a pick change while a burst plays leaves no offset; a
  retrigger within a burst can leak a small one, which the DC cap above
  removes. Each string draws its own
  xorshift stream; `reset` reseeds it and clears the loop.

`strings::Body` is the body filter: `resonator::ResonatorBank` with eight
fixed modes from 100 Hz to 2.2 kHz, every frequency divided by `size`
(0.5–2), mixed with the dry string by `mix` (0–1). Being linear, one body can
follow the sum of many strings. `ResonatorBank` is a reusable parallel bank of
up to 32 `filter::Biquad` band-passes, each with 0 dB peak gain, a Q of
π·f·T60/ln 1000 for its decay time and its own gain; modes at or past Nyquist
or with non-finite gains are silent.

Tests check the fundamental within 1 cent for every note 28–100 at 44.1, 48
and 96 kHz, with and without heavy damping and dispersion (phase advance of
the fundamental between two Hann windows), at every fourth note at 8 and
768 kHz, and at the 12-sample shortest period; the fundamental's T60 within
10 % for notes 28–100, decays of 0.3–6 s and damping 0 and 0.7; the sixth
partial decaying with the fundamental at damping 0 (within 10 %), faster at
each damping step and below a quarter of it at damping 1; the sixth
partial's T60 within 10 % at 44.1, 96 and 192 kHz against 48 kHz, and a
rate-independent pick low-pass; harmonics 4 and 8 (pick position 1/4) and 5
and 10 (1/5) at least 15 dB under their neighbours over eight seeds; the
eighth-partial stretch rising by more than 2 cents per dispersion step to
over 100 cents and within 25 % across an octave; no offset after a pick
change mid-burst and retrigger offsets falling at least 40 dB from 1 s to
6 s; a 30 s, fully damped string retriggered mid-burst losing energy and at
least half its offset over 10 s; the tuning all-pass's exact phase delay and unit
energy; a restrike at 82 Hz, 165 Hz and 1.98 kHz stepping no more than three
times the ringing string's largest step and leaving under 1e−4 of the old
note two new loop lengths later; a second restrike 0–1200 samples later, after
jumps of 82→82, 55→880→440 and 82→1975 Hz, keeping that step bound plus the
largest step of the same two plucks on a fresh string; a loop lengthened by dropping stiffness
and damping five samples after a silent restrike leaving under 1e−4 of the
old note; a restrike drawing different noise from a
fresh pluck and matching `pluck` on a silent string; bit-exact replay per seed and after `reset`; linear velocity; release
to silence; finite output under 8 for hostile settings and notes at 8, 48
and 768 kHz; and a finite body for NaN and infinite settings. Resonator tests
check a mode's gain at its centre within 1 % and its T60 within 5 %.
`strings_parity.rs` compares seventeen 9600-frame sequences of plucks, releases,
retriggers (one within a burst), settings and body changes, and out-of-range values (left: string,
right: body) with the NumPy reference within two Float32 epsilons.

## Wavetable voice

`wavetable::Synth<VOICES>` is a polyphonic wavetable voice bank. Each voice
reads two `oscillator::WavetableOscillator`s (mipmapped, Catmull–Rom reads,
level crossfades and frame blending, described under Oscillators) from the
tables passed to `process(tables)`, so the owner decides where tables live and
switching one is a pointer change. Oscillator `position` (0–1) morphs through
the table's frames by blending the two neighbouring frames, the scanned
wavetable described by C. Roads, *The Computer Music Tutorial* (MIT Press,
1996), ch. 4. Each oscillator also has a level
(0–1), a transpose (±48 semitones) and a detune (±100 cents). Their mix feeds
one `filter::StateVariable` per voice (low-, band- or high-pass; cutoff
20 Hz–20 kHz, capped at 0.45 × rate; resonance r gives Q = 0.5·40^r, 0.5–20;
key tracking moves the cutoff by up to one octave per octave from middle C).
The filter is redesigned only when its cutoff or Q changes. An amp envelope and
a mod envelope (`modulation::Envelope`, exponential, retriggered from the
current level, stages up to 20 s), two LFOs (`modulation::Lfo`, 0.01–50 Hz,
seeded per voice, restarted on every note) and velocity sensitivity s (gain
1 − s·(1 − velocity)) complete the voice.

Modulation goes through a `modulation::ModMatrix` per voice with eight slots.
Sources are the mod envelope, both LFOs, velocity, key ((key − 60)/60) and the
mod wheel; destinations are each oscillator's position (±1) and level (±1),
pitch (±24 semitones on both oscillators), cutoff (±8 octaves) and resonance
(±1). Slot amounts are −1 to 1 and ramp over 5 ms when a patch changes, and a
slot that changes source or destination fades out before the new route fades
in. A starting note settles every ramp, so its first sample already carries the
patch. Pitch bend reaches ±48 semitones. Voices come from
`voice::VoiceAllocator` (oldest stolen); a voice that went silent restarts its
phases, filter and envelopes, a stolen or retriggered one keeps them. Note-on
with velocity 0, NaN or infinity is a note-off. `Synth::new` accepts 8–768 kHz;
nothing allocates after construction.

Tables are 2048-sample frames (`FRAME_SIZE`, the common single-cycle
convention), at most 256 per table, built off the audio thread:

- **Drawing.** `cycle_from_harmonics` sums sines at amplitude and phase (in
  cycles) for harmonics 1–1023 through one inverse FFT; `cycle_from_points`
  draws straight segments between breakpoints (phase in [0, 1), strictly
  rising) that wrap from the last point to the first. `table_from_harmonics`
  and `table_from_points` build whole tables. These are the data calls a table
  editor (K-12) will make.
- **Import.** `read_samples` parses a RIFF/WAVE file in plain Rust (no new
  dependency): PCM 8, 16, 24 and 32 bit and IEEE float 32 and 64 bit, plain or
  extensible headers, any channel count (averaged), with odd chunk sizes padded.
  It returns `WavError` for a missing RIFF or WAVE tag, a missing `fmt ` or
  `data` chunk, a chunk running past the end, an unsupported encoding or
  block size, a non-finite sample or no samples. `cycles_from_samples` cuts the
  samples into cycles of the given length (8–16384) or infers 2048 when the
  length is a multiple of it, else the whole file when its length is a power of
  two; anything else is `CycleLength`. Cycles of another length are resampled
  to 2048 through their spectrum (FFT for powers of two, a direct DFT
  otherwise), keeping harmonics below both Nyquists and dropping DC, which
  every table level drops anyway. `read_table` does all of
  it.
- **Factory tables.** `FACTORY_TABLES` are generated from Fourier series and
  peak-normalised, so no binary table is committed: basic shapes (sine,
  triangle, saw, square), a pulse whose width sweeps from 50 % to 5 % over 16
  frames, five vowel formants (three Lorentzian peaks per vowel at the average
  formant frequencies of G. E. Peterson and H. L. Barney, "Control Methods Used
  in a Study of the Vowels", *JASA* 24(2), 1952, over a 110 Hz fundamental)
  and a harmonic sweep that doubles the number of 1/k harmonics each frame up
  to 256.
- **Exchange.** `table_exchange()` returns a `TableSender` for the thread that
  builds tables and a `TableReceiver` for the audio thread. `receive` swaps a
  pending table into the caller's `Box<Wavetable>` with one atomic exchange and
  parks the old one in a retired slot; it allocates, frees and locks nothing,
  and it waits (returns false) while a retired table is uncollected so the
  audio thread never drops one. `send` and `collect` free retired and
  superseded tables on the sender's thread; `send` collects before and after
  it publishes, so a table the receiver takes meanwhile cannot hold the new
  one back. `receive` takes `&mut self`, so there is one receiver. Whichever
  end drops last frees what is still pending, so keep the sender alive until
  the audio side has dropped its receiver.

Tests check an alias and interpolation ceiling across a note sweep (a saw
table on keys 24–108 in steps of 6, each bent onto a 10 Hz grid so the window
holds whole cycles: everything off the harmonics stays below −80 dB of the
fundamental; measured −82.2 dB at key 78); position 0.2 on four frames equal to
0.4 × frame 0 + 0.6 × frame 1 through a resonant filter (within 2e−6); a
matrix-driven position matching the same static position sample for sample;
pitch routes, bend, transposed and detuned oscillators (within 0.1 %),
key-tracked and envelope-routed cutoff, velocity scaling (within 1e−6) and
release, sustain and choke; drawn harmonics within 1e−6 of their sum and played
within 0.01 dB of their amplitudes; breakpoint shapes within 1e−6 and rejected
point lists; each factory table's frame count, peak and characteristic
harmonics; the WAV reader on PCM 8/16/24/32 (within half an LSB), float 32/64
and stereo, an extensible header and thirteen malformed files; inferred,
given, resampled (within 1e−5) and rejected cycle lengths; and the exchange in
order, while a retired table is held, and across threads.
`wavetable_parity.rs` compares fourteen 6000-frame sequences (every factory
table, drawn and breakpoint tables, all six LFO shapes, each source and
destination, filter modes, chords with stealing and the sustain pedal, bends
and the mod wheel, route amount and source changes while a note sounds,
velocity sensitivity, a high note crossing mip levels under pitch modulation,
and retriggering during release) with the NumPy reference within two Float32
epsilons. `realtime.rs` plays sixteen voices through patch, route, note and
table changes, including a received table, without allocating.

## Modal mallets and bells

`modal::Synth<VOICES>` is a polyphonic modal synthesiser for struck bars,
tubes, bells and glasses: each voice is a bank of up to nine two-pole
resonators driven by a mallet force pulse (J.-M. Adrien, "The Missing Link:
Modal Synthesis", in G. De Poli, A. Piccialli and C. Roads (eds.),
*Representations of Musical Signals*, MIT Press, 1991). `new` accepts 8–768 kHz
and returns `None` otherwise; nothing allocates afterwards. Voices come from
`voice::VoiceAllocator` (oldest steal) with `note_on`, `note_off`,
`set_sustain`, `choke`, `release_all` and `reset`; a note-on with a
non-finite or non-positive velocity is a note-off. Restriking a ringing key
adds a new strike to the modes that are still ringing; a voice taken for
another key or model starts from silence.

Each mode is the impulse-invariant resonator
y[n] = 2r cos θ · y[n−1] − r² · y[n−2] + g r sin θ · x[n−1], whose impulse
response is exactly g rⁿ sin(nθ): θ = 2πf/fs puts the mode on its table
frequency and r = 10^(−3/(T60·fs)) gives its T60 exactly at every rate. (The
`resonator::ResonatorBank` band-passes are bilinear, so their decay drifts
towards Nyquist; they are used only for the tube below.) Modes under 20 Hz
or above 0.45·fs are dropped.

`Settings::model` chooses a mode table, with frequencies relative to the
played note (N. H. Fletcher and T. D. Rossing, *The Physics of Musical
Instruments*, 2nd ed., Springer, 1998, chapters 2, 3, 19 and 21):

- **UniformBar**: the first six bending modes of a free-free Euler–Bernoulli
  bar, (βₙ/β₁)² for the roots of cos β cosh β = 1: 1, 2.756, 5.404, 8.933,
  13.34 and 18.64.
- **Marimba** and **Vibraphone**: undercut bars tuned to 1 : 4 : 9.2 and
  1 : 4 : 10.
- **TubularBell**: eight free-free modes of a tube scaled so the fourth sits
  an octave above the note, because the strike note of a chime is heard about
  an octave below its fourth mode (modes 4–6 lie near 2 : 3 : 4).
- **ChurchBell**: the named partials of a tuned bell: hum 0.5, prime 1,
  minor-third tierce 1.2, quint 1.5, nominal 2, then 2.5, 2.667, 3 and 4.
- **Glass**: the inextensional bending modes of a thin ring,
  n(n² − 1)/√(n² + 1) for n = 2–7, relative to n = 2.

The per-mode gains (normalised to sum to 1) and decay multipliers in each
table are our own voicing, not measured values.

- **Decay** (`decay_s`, 0.05–30 s) and **damping** (0–1): mode k with
  note-relative frequency ρₖ and table multiplier dₖ has
  T60 = `decay_s` · dₖ · ρₖ^(−damping), clamped to 5 ms–60 s, so damping 1
  makes the decay time inversely proportional to frequency.
- **Release** (`release_s`, 0.01–30 s) caps every mode's T60 once the key
  (and the sustain pedal) is up, like a damper. Settings changes recompute
  every sounding voice's decays but keep its table and pitch.
- **Mallet** (`hardness`, 0–1). The force is a raised-cosine contact pulse
  (1 − cos(2π(n + ½)/L))/L of unit area, scaled by velocity, so low modes
  get the same strike at every hardness. Its length L is the contact time,
  3 ms at hardness 0 down to 0.2 ms at hardness 1 on an exponential scale.
  A shorter contact has a wider spectrum (first zero at 2/contact time), so a
  harder mallet excites the upper modes more.
- **Strike position** (`position`, 0–0.5 of the length from the end). Bar and
  tube modes are weighted by the free-free mode shape
  ½(cosh βx + cos βx − σ(sinh βx + sin βx)), σ = (cosh β − cos β)/(sinh β −
  sin β), which is 1 at the end. Striking at 0.224 silences the first mode,
  and striking the centre silences every antisymmetric mode. The tuned bars
  use the uniform bar's shapes for their first three modes, which places the
  nodes only approximately. Bells and glasses ignore position.
- **Tube** (0–1) adds `resonator::ResonatorBank` with one mode at the note
  frequency and a 0.2 s T60, like a marimba's resonator tube.
- **Tremolo** (`tremolo_rate_hz` 0–12 Hz, `tremolo_depth` 0–1) multiplies
  the voice sum by 1 − depth·½(1 − cos 2πφ), the rotating-disc amplitude
  modulation of a vibraphone; one phase is shared by all voices.

A decay change on a ringing mode rescales its older state sample by
r_old/r_new, so the tone carries on at its current amplitude with the new
decay instead of jumping.
`modal::ModeResonator` (one mode with that rescaling) and `modal::Mallet`
(the pulse) are public so other struck voices can reuse them, and
`modal::Ratio::Cantilever` gives clamped-free beam ratios.

With the tube off, a voice's output is bounded by its velocity times the
number of strikes still ringing, because the pulse has unit area, |g rⁿ sin nθ| ≤ g and the
gains sum to 1. A voice goes idle after its force has ended and the summed
mode and tube magnitudes stay under 1e−6 for one period of its lowest mode (at least
64 samples).

Tests check every mode within 1 cent of its table frequency for all six
models at notes 48, 60 and 72 at 44.1, 48 and 96 kHz (phase advance between
two Hann windows); every mode's T60 within 1 % at 44.1 and 96 kHz with
damping 0.6; the table ratios against the published bar, chime and ring
values and the marimba and vibraphone tunings and the beam roots against cos β cosh β = 1; the spectral centroid
rising at every hardness step and by more than 20 % from 0 to 1 for every
model; the first mode at least 60 dB down when struck at its computed node
(within 0.0005 of 0.224), the second at its node near 0.132, and modes 2, 4
and 6 at the centre, while the symmetric modes stay within 12 dB; the
mallet's unit area and length; damping and release laws; no rise in level
when a damped mode's decay is restored; the tube faded under 1e−5 when a
voice goes idle; band-limited
tables; two dry strikes staying under twice their velocity; tremolo
gain within 1e−6; bit-exact replay and `reset`; linear velocity; release to
silence with a sustain hold; and finite output under 8 for hostile settings
at 8 kHz to 768 kHz. `modal_parity.rs` compares eighteen 9600-frame sequences
(every model, chords, stealing, restrikes after damping, sustain, settings
changes, the tube going idle, extreme
keys and out-of-range values) with the NumPy reference within two Float32
epsilons, and `realtime.rs` checks that striking, damping and setting changes
allocate nothing.

## Electric piano

`epiano::Synth<VOICES>` models a tine electric piano: a hammer strikes a
cantilevered tine coupled to a tone bar, and an electromagnetic pickup turns
the tine's motion into voltage (F. Pfeifle and R. Bader, "Tone production of
the Wurlitzer and Rhodes e-pianos", in A. Schneider (ed.), *Studies in Musical
Acoustics and Psychoacoustics*, Springer, 2017; G. Shear, master's thesis on
modelling the Rhodes pickup, University of California, Santa Barbara, 2011).
It is built from `dsp::modal`: each voice is up to five `modal::ModeResonator`
two-pole modes driven by a `modal::Mallet` raised-cosine force pulse, then a
memoryless pickup and a differentiator. `new` accepts 8–768 kHz and returns
`None` otherwise; nothing allocates afterwards. Voices come from
`voice::VoiceAllocator` (oldest steal) with `note_on`, `note_off`,
`set_sustain`, `choke`, `release_all` and `reset`; a non-finite or
non-positive velocity is a note-off. Restriking a ringing key adds to the
modes still ringing; a voice taken for another key starts from silence.
`process` returns a stereo frame.

- **Tine** (`epiano::TINE`): the first four bending modes of a clamped-free
  Euler–Bernoulli beam, (βₙ/β₁)² for the roots of cos β cosh β = −1
  (`modal::Ratio::Cantilever`): 1, 6.267, 17.55 and 34.39 (N. H. Fletcher and
  T. D. Rossing, *The Physics of Musical Instruments*, 2nd ed., Springer,
  1998, chapter 2). The tuning spring that sets a real tine's pitch also
  shifts its upper partials; we keep the ideal-beam ratios. Mode gains and
  decay multipliers (0.2, 0.05, 0.02 and 0.012 of the tone-bar decay) are our
  own voicing. Modes above 0.45·fs are dropped; a note whose fundamental is
  under 20 Hz or above 0.45·fs is silent and frees its voice once the
  hammer contact (at most 8 ms) and 64 quiet samples have passed.
- **Tone bar** (`tone_bar`, 0–1): a mode at the note frequency whose gain is
  `tone_bar`/2. Tuned to the tine's fundamental, it carries the long sustain
  after the tine's own fundamental (a fifth of the decay) has faded, giving
  the two-stage decay of the instrument. The pickup really senses only the
  tine, which the tone bar keeps swinging through their coupling; we add the
  tone-bar mode to the tine displacement as a phenomenological stand-in for
  that coupled fork mode.
- **Decay** (`decay_s`, 0.2–30 s) is the tone-bar T60 at middle C. It scales
  as T60 = `decay_s` · (f/f₆₀)^(−½), so each octave up shortens it by √2;
  every mode is clamped to 5 ms–60 s.
- **Hammer** (`hardness`, 0–1). A felt or neoprene tip compressed by δ
  pushes back as Kδᵖ; a mass meeting such a spring at speed v stays in
  contact for a time proportional to v^(−(p−1)/(p+1)) (Fletcher and Rossing,
  chapter 12). With p = 2.5 the contact time is
  c · v^(−3/7) periods of the note, where c runs exponentially from 0.6
  (hardness 0) to 0.15 (hardness 1), clamped to 0.05–1 period and to 8 ms.
  The force is the unit-area raised cosine of that length scaled by velocity,
  so a faster strike is both louder and shorter. A shorter pulse has a wider
  main lobe (first zero at 2/contact time) and drives the upper tine modes
  harder. Below hardness 1 the second tine mode can fall in the pulse's side
  lobes, so most of the velocity brightening comes from the pickup.
- **Pickup** (`offset`, `drive`, 0–1). The flux through the coil falls off
  with the tine tip's distance from the pole piece; we use the single-pole
  profile Φ(u) = 1/(1 + u²), u = rest + reach · x, where x is the summed mode
  displacement. The output is Faraday's law, v[n] = (Φ(u[n−1]) − Φ(u[n])) ·
  norm, with norm = 1/(Φ′max · reach · 2 sin(πf₀/fs)), so at offset 0 a small
  motion at the fundamental passes at unit gain whatever the drive or note;
  at offset 1 the slope at the rest point is about 9 dB lower.
  `drive` sets reach from 0.05 to 1.5, the tine's travel relative to the
  field. `offset` 0 puts the rest point on the flux curve's inflection at
  1/√3, where the curve has no second-order term and the output is mostly
  odd harmonics; raising it moves the rest point towards the pole centre,
  rest = (1 − 0.8 · offset)/√3, and the growing asymmetry adds even
  harmonics. A harder strike or more drive swings the tine further into the
  curve, which is what makes the tone bark. A settings change recomputes the
  previous flux from the previous displacement, so the voice continues
  exactly as if it had always had the new curve, with no flux step. The new
  curve itself still applies at once, so hosts should ramp pickup and
  tremolo settings (the `keys` plug-in smooths every control).
- **Damper** (`damper_s`, 0.01–30 s) caps every mode's T60 once the key and
  the sustain pedal are up. **Thump** (0–1): the felt landing on the tine is
  a negative raised-cosine force pulse one note period long (at most 8 ms),
  of area `thump`/2, into the damped modes.
- **Tremolo** (`tremolo_rate_hz` 0–12 Hz, `tremolo_depth` 0–1) pans the voice
  sum: left 1 − depth·½(1 − cos 2πφ), right 1 − depth·½(1 + cos 2πφ), so the
  two channels always sum to the mono output at full depth and are equal at
  depth 0. One phase is shared by all voices.

The pickup is memoryless and not oversampled. Its harmonics fall off
geometrically, but at high drive on the highest notes they can alias; this
is not measured.

Tests check every third key from 21 to 108 within 1 cent at 44.1, 48 and 96
kHz (phase advance between two Hann windows, linear pickup); the cantilever
ratios and roots; the tone-bar T60 within 2 % of the note law and falling
for keys 36–84; designed decays and clamps; the spectral centroid rising at
every velocity step for keys 36–84 (by over 15 % with the default voicing,
and over 30 % with a linear pickup at hardness 1); contact times on the
v^(−3/7) law within 1e−12 and their clamps; the pickup's even-to-odd
harmonic ratio below −35 dB at offset 0, rising by over 5 dB at each quarter
step and by over 35 dB in all; unit small-signal gain within 0.1 %; the
damper T60 within 3 % at 44.1 and 96 kHz; the thump adding a release
component and the voice then going idle; sustain; tremolo channels summing
to the mono output within 1e−6 with full swing; a voice whose pickup moves
mid-note matching, sample for sample, one that had the new curve from the
start; keys with an out-of-range fundamental silent and idle; superposition
of voices; and finite output under 16 for hostile settings and full 16-voice
chords at 8 kHz to 768 kHz, with bit-exact replay and `reset`. Mutating the
decay law, contact law, pickup rest point, flux recompute, damper cap,
tuning, tremolo law, thump level or pickup normalisation fails at least one
of them (the thump level only through parity). `epiano_parity.rs` compares
sixteen 9600-frame stereo sequences at 48 kHz (velocities, extreme voicings,
chords, stealing, restrikes, thump, sustain, tremolo, settings changes,
extreme keys and out-of-range values) with the NumPy reference within two
Float32 epsilons, and `realtime.rs` checks that striking, damping and
panning allocate nothing.
