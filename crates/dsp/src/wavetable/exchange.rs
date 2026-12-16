use crate::oscillator::Wavetable;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicPtr, Ordering};

const _: () = {
    const fn sendable<T: Send + Sync>() {}
    sendable::<Wavetable>();
};

struct Slots {
    incoming: AtomicPtr<Wavetable>,
    retired: AtomicPtr<Wavetable>,
}

impl Slots {
    fn take(slot: &AtomicPtr<Wavetable>) -> Option<Box<Wavetable>> {
        let pointer = slot.swap(ptr::null_mut(), Ordering::AcqRel);
        if pointer.is_null() {
            None
        } else {
            Some(unsafe { Box::from_raw(pointer) })
        }
    }
}

impl Drop for Slots {
    fn drop(&mut self) {
        drop(Self::take(&self.incoming));
        drop(Self::take(&self.retired));
    }
}

pub struct TableSender {
    slots: Arc<Slots>,
}

pub struct TableReceiver {
    slots: Arc<Slots>,
}

pub fn table_exchange() -> (TableSender, TableReceiver) {
    let slots = Arc::new(Slots {
        incoming: AtomicPtr::new(ptr::null_mut()),
        retired: AtomicPtr::new(ptr::null_mut()),
    });
    (
        TableSender {
            slots: Arc::clone(&slots),
        },
        TableReceiver { slots },
    )
}

impl TableSender {
    pub fn send(&self, table: Wavetable) {
        self.collect();
        let pointer = Box::into_raw(Box::new(table));
        let replaced = self.slots.incoming.swap(pointer, Ordering::AcqRel);
        if !replaced.is_null() {
            drop(unsafe { Box::from_raw(replaced) });
        }
        self.collect();
    }

    pub fn collect(&self) -> bool {
        Slots::take(&self.slots.retired).is_some()
    }
}

impl TableReceiver {
    pub fn receive(&mut self, current: &mut Box<Wavetable>) -> bool {
        if !self.slots.retired.load(Ordering::Acquire).is_null() {
            return false;
        }
        let Some(table) = Slots::take(&self.slots.incoming) else {
            return false;
        };
        let previous = std::mem::replace(current, table);
        self.slots
            .retired
            .store(Box::into_raw(previous), Ordering::Release);
        true
    }
}

#[cfg(test)]
#[path = "exchange_tests.rs"]
mod tests;
