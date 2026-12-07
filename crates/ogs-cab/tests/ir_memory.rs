//! Memory regression test for the IR resampler.

use ogs_cab::ir::IrData;
use ogs_cab::PreparedIr;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

struct CountingAllocator;

// SAFETY: delegates every operation to the system allocator and only records the
// requested sizes in an atomic.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size > layout.size() {
            ALLOCATED.fetch_add(new_size - layout.size(), Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn long_low_rate_ir_allocation_stays_bounded() {
    let ir = IrData {
        samples: vec![0.0; 1_000_000],
        sample_rate: 8_000,
        name: "low-rate".to_string(),
    };

    let before = ALLOCATED.load(Ordering::Relaxed);
    let prepared = PreparedIr::new(&ir, 192_000).expect("prepare low-rate IR");
    let allocated = ALLOCATED.load(Ordering::Relaxed) - before;
    drop(prepared);

    // The retained source copy is 4 MB; capping the source before resampling
    // keeps the rest small. Resampling the full 1M-frame source to 192 kHz would
    // allocate about 96 MB.
    assert!(
        allocated < 16 * 1024 * 1024,
        "PreparedIr::new allocated {allocated} bytes for a low-rate IR"
    );
}
