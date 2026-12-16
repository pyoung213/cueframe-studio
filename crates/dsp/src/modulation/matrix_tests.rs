use super::*;

const RATE_HZ: f32 = 48_000.0;
const SMOOTHING: usize = 48;

type Matrix = ModMatrix<2, 2, 4>;

fn route(source: usize, destination: usize, amount: f32) -> Option<Route> {
    Some(Route {
        source,
        destination,
        amount,
    })
}

fn largest_step(outputs: &[[f32; 2]], destination: usize) -> f32 {
    outputs
        .windows(2)
        .map(|pair| (pair[1][destination] - pair[0][destination]).abs())
        .fold(0.0, f32::max)
}

#[test]
fn routes_sum_scaled_sources_into_their_destinations() {
    let mut matrix = Matrix::new(0.0, RATE_HZ);
    matrix.write_source(0, 0.5);
    matrix.write_source(1, -1.0);
    assert!(matrix.set_route(0, route(0, 0, 1.0)));
    assert!(matrix.set_route(1, route(1, 0, 0.25)));
    assert!(matrix.set_route(3, route(1, 1, -0.5)));
    assert_eq!(matrix.process(), [0.25, 0.5]);
}

#[test]
fn amount_changes_ramp_over_the_smoothing_time_and_land_exactly() {
    let mut matrix = Matrix::new(1.0, RATE_HZ);
    matrix.write_source(0, 1.0);
    matrix.set_route(0, route(0, 0, 1.0));
    matrix.reset();
    matrix.set_route(0, route(0, 0, -1.0));
    let outputs: Vec<[f32; 2]> = (0..SMOOTHING + 2).map(|_| matrix.process()).collect();
    assert!((outputs[0][0] - (1.0 - 2.0 / SMOOTHING as f32)).abs() < 1e-6);
    assert_eq!(outputs[SMOOTHING - 1][0], -1.0);
    assert!(largest_step(&outputs, 0) <= 2.0 / SMOOTHING as f32 + 1e-6);
}

#[test]
fn reassigning_a_slot_fades_the_old_route_out_before_the_new_one_in() {
    let mut matrix = Matrix::new(1.0, RATE_HZ);
    matrix.write_source(0, 1.0);
    matrix.write_source(1, 1.0);
    matrix.set_route(2, route(0, 0, 1.0));
    matrix.reset();
    matrix.set_route(2, route(1, 1, 0.5));
    let outputs: Vec<[f32; 2]> = (0..3 * SMOOTHING).map(|_| matrix.process()).collect();
    assert_eq!(outputs[SMOOTHING - 1], [0.0, 0.0]);
    assert!(outputs[..SMOOTHING].iter().all(|o| o[1] == 0.0));
    assert_eq!(outputs[2 * SMOOTHING - 1], [0.0, 0.5]);
    assert!(largest_step(&outputs, 0) <= 1.0 / SMOOTHING as f32 + 1e-6);
    assert!(largest_step(&outputs, 1) <= 0.5 / SMOOTHING as f32 + 1e-6);
    matrix.set_route(2, None);
    let outputs: Vec<[f32; 2]> = (0..2 * SMOOTHING).map(|_| matrix.process()).collect();
    assert_eq!(outputs[SMOOTHING - 1], [0.0, 0.0]);
    assert!(largest_step(&outputs, 1) <= 0.5 / SMOOTHING as f32 + 1e-6);
}

#[test]
fn returning_to_the_active_route_mid_fade_ramps_straight_back() {
    let mut matrix = Matrix::new(1.0, RATE_HZ);
    matrix.write_source(0, 1.0);
    matrix.set_route(0, route(0, 0, 1.0));
    matrix.reset();
    matrix.set_route(0, route(1, 1, 1.0));
    (0..SMOOTHING / 2).for_each(|_| _ = matrix.process());
    matrix.set_route(0, route(0, 0, 1.0));
    let outputs: Vec<[f32; 2]> = (0..2 * SMOOTHING).map(|_| matrix.process()).collect();
    assert_eq!(outputs[SMOOTHING - 1], [1.0, 0.0]);
    assert!(outputs.iter().all(|o| o[1] == 0.0));
}

#[test]
fn set_source_glides_while_write_source_jumps() {
    let mut matrix = Matrix::new(1.0, RATE_HZ);
    matrix.set_route(0, route(0, 0, 1.0));
    matrix.set_route(1, route(1, 1, 1.0));
    matrix.reset();
    matrix.set_source(0, 1.0);
    matrix.write_source(1, 1.0);
    let first = matrix.process();
    assert!((first[0] - 1.0 / SMOOTHING as f32).abs() < 1e-6);
    assert_eq!(first[1], 1.0);
}

#[test]
fn invalid_routes_are_refused_and_values_are_sanitized() {
    let mut matrix = Matrix::new(0.0, RATE_HZ);
    assert!(!matrix.set_route(4, route(0, 0, 1.0)));
    assert!(!matrix.set_route(0, route(2, 0, 1.0)));
    assert!(!matrix.set_route(0, route(0, 2, 1.0)));
    matrix.write_source(0, f32::NAN);
    matrix.write_source(1, 2.0);
    matrix.write_source(9, 1.0);
    matrix.set_route(0, route(0, 0, 1.0));
    matrix.set_route(1, route(1, 1, 5.0));
    matrix.set_route(2, route(1, 0, f32::INFINITY));
    assert_eq!(matrix.process(), [0.0, 2.0]);
    matrix.set_smoothing(f32::NAN, RATE_HZ);
    matrix.set_route(1, route(1, 1, -1.0));
    assert_eq!(matrix.process(), [0.0, -2.0]);
}

#[test]
fn resending_routes_every_block_still_lands_amounts_and_completes_switches() {
    let mut matrix = Matrix::new(1.0, RATE_HZ);
    matrix.write_source(0, 1.0);
    matrix.write_source(1, 1.0);
    matrix.set_route(0, route(0, 0, 1.0));
    matrix.reset();
    let mut last = [0.0; 2];
    for _ in 0..20 {
        matrix.set_route(0, route(1, 1, 0.5));
        for _ in 0..16 {
            last = matrix.process();
        }
    }
    assert_eq!(last, [0.0, 0.5]);
    for _ in 0..10 {
        matrix.set_route(0, route(1, 1, -0.5));
        last = matrix.process();
    }
    assert!((last[1] - (0.5 - 10.0 / SMOOTHING as f32)).abs() < 1e-6);
}

#[test]
fn reassigning_without_smoothing_switches_on_the_same_sample() {
    let mut matrix = Matrix::new(0.0, RATE_HZ);
    matrix.write_source(0, 1.0);
    matrix.write_source(1, 1.0);
    matrix.set_route(0, route(0, 0, 1.0));
    assert_eq!(matrix.process(), [1.0, 0.0]);
    matrix.set_route(0, route(1, 0, 1.0));
    assert_eq!(matrix.process(), [1.0, 0.0]);
}
