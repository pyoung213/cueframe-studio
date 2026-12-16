use super::*;
use crate::wavetable::{FactoryTable, table_from_points};

fn flat(value: f32) -> Wavetable {
    table_from_points(&[vec![(0.0, value)], vec![(0.0, value), (0.5, -value)]]).unwrap()
}

#[test]
fn a_sent_table_replaces_the_current_one_and_the_old_one_returns_for_disposal() {
    let (sender, mut receiver) = table_exchange();
    let mut current = Box::new(FactoryTable::BasicShapes.build().unwrap());
    assert!(!receiver.receive(&mut current));
    sender.send(flat(1.0));
    assert!(receiver.receive(&mut current));
    assert_eq!(current.frames(), 2);
    sender.send(flat(0.5));
    sender.send(FactoryTable::Formant.build().unwrap());
    assert!(receiver.receive(&mut current));
    assert_eq!(current.frames(), 5);
    assert!(!receiver.receive(&mut current));
    assert!(sender.collect());
    assert!(!sender.collect());
}

#[test]
fn the_receiver_waits_while_a_retired_table_is_uncollected() {
    let (sender, mut receiver) = table_exchange();
    let mut current = Box::new(flat(1.0));
    sender.send(flat(0.5));
    assert!(receiver.receive(&mut current));
    let pending = Box::into_raw(Box::new(FactoryTable::Formant.build().unwrap()));
    receiver.slots.incoming.store(pending, Ordering::Release);
    assert!(!receiver.receive(&mut current));
    assert_eq!(current.frames(), 2);
    assert!(sender.collect());
    assert!(receiver.receive(&mut current));
    assert_eq!(current.frames(), 5);
}

#[test]
fn tables_cross_threads_while_the_receiver_keeps_reading() {
    let (sender, mut receiver) = table_exchange();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = Arc::clone(&done);
    let producer = std::thread::spawn(move || {
        for frames in 1..=40_usize {
            sender.send(table_from_points(&vec![vec![(0.0, 1.0), (0.5, -1.0)]; frames]).unwrap());
        }
        while !finished.load(Ordering::Acquire) {
            sender.collect();
            std::thread::yield_now();
        }
    });
    let mut current = Box::new(flat(1.0));
    let mut seen = Vec::new();
    while seen.last() != Some(&40) {
        if receiver.receive(&mut current) {
            seen.push(current.frames());
        }
        std::hint::spin_loop();
    }
    done.store(true, Ordering::Release);
    producer.join().unwrap();
    assert!(seen.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn a_send_leaves_no_retired_table_behind_to_block_the_receiver() {
    let (sender, mut receiver) = table_exchange();
    let mut current = Box::new(flat(1.0));
    sender.send(flat(0.5));
    let parked = Box::into_raw(Box::new(flat(0.25)));
    sender.slots.retired.store(parked, Ordering::Release);
    sender.send(FactoryTable::Formant.build().unwrap());
    assert!(sender.slots.retired.load(Ordering::Acquire).is_null());
    assert!(receiver.receive(&mut current));
    assert_eq!(current.frames(), 5);
}
