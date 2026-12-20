struct TestAllocator;

thread_local! {
    static LIVE_BYTES: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
    static ALLOCATIONS: std::cell::Cell<Option<(usize, usize, usize)>> = const { std::cell::Cell::new(None) };
}

fn account_bytes(added: usize, removed: usize) {
    let _ = LIVE_BYTES.try_with(|bytes| {
        if let Some((live, peak)) = bytes.get() {
            let live = live.saturating_sub(removed) + added;
            bytes.set(Some((live, peak.max(live))));
        }
    });
}

fn count_allocation(size: usize, grew: bool) {
    let _ = ALLOCATIONS.try_with(|counts| {
        if let Some((calls, growths, bytes)) = counts.get() {
            counts.set(Some((calls + 1, growths + usize::from(grew), bytes + size)));
        }
    });
}

unsafe impl std::alloc::GlobalAlloc for TestAllocator {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        count_allocation(layout.size(), false);
        account_bytes(layout.size(), 0);
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        count_allocation(layout.size(), false);
        account_bytes(layout.size(), 0);
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        account_bytes(0, layout.size());
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, size: usize) -> *mut u8 {
        count_allocation(size, true);
        account_bytes(size, layout.size());
        unsafe { std::alloc::System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static TEST_ALLOCATOR: TestAllocator = TestAllocator;

pub(crate) fn allocations(f: impl FnOnce()) -> (usize, usize, usize) {
    let (counts, _) = measured_allocations(f);
    counts
}

pub(crate) fn measured_allocations(f: impl FnOnce()) -> ((usize, usize, usize), usize) {
    LIVE_BYTES.set(Some((0, 0)));
    ALLOCATIONS.set(Some((0, 0, 0)));
    f();
    (ALLOCATIONS.take().unwrap(), LIVE_BYTES.take().unwrap().1)
}
