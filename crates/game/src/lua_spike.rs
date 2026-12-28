//! Feasibility spike for Luau scripting (`SPIKE_MLUA.md`). Not a scripting API.

use mlua::{Lua, Thread};

/// Runs Luau's C++ static constructors. Nothing does it on
/// `wasm32-unknown-unknown`, and Luau traps (divide by zero) without them.
/// Must run before the first [`Lua`] state.
fn init_runtime() {
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    {
        unsafe extern "C" {
            fn __wasm_call_ctors();
        }
        static CTORS: std::sync::Once = std::sync::Once::new();
        // SAFETY: the linker defines it, and `Once` keeps it to one call.
        CTORS.call_once(|| unsafe { __wasm_call_ctors() });
    }
}

/// Rust and WASI libc must share one allocator, or they hand out the same
/// linear memory twice.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod allocator {
    use std::alloc::{GlobalAlloc, Layout};
    use std::ffi::c_void;

    struct LibcAllocator;

    unsafe extern "C" {
        fn posix_memalign(ptr: *mut *mut c_void, align: usize, size: usize) -> i32;
        fn free(ptr: *mut c_void);
    }

    // SAFETY: `posix_memalign` returns memory of the asked size and alignment,
    // and `free` releases exactly those pointers.
    unsafe impl GlobalAlloc for LibcAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let mut ptr = std::ptr::null_mut();
            let align = layout.align().max(size_of::<usize>());
            if unsafe { posix_memalign(&mut ptr, align, layout.size()) } != 0 {
                return std::ptr::null_mut();
            }
            ptr.cast()
        }

        unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
            unsafe { free(ptr.cast()) };
        }
    }

    #[global_allocator]
    static ALLOCATOR: LibcAllocator = LibcAllocator;
}

/// Runs a script crossing every boundary the spike is about: Rust calls,
/// errors, coroutines and the sandbox.
pub fn smoke_test() -> Result<String, String> {
    init_runtime();
    run().map_err(|e| e.to_string())
}

fn run() -> mlua::Result<String> {
    let lua = Lua::new();
    let double = lua.create_function(|_, n: i32| Ok(n * 2))?;
    lua.globals().set("double", double)?;
    let fail = lua.create_function(|_, ()| Err::<(), _>(mlua::Error::runtime("from Rust")))?;
    lua.globals().set("fail", fail)?;
    lua.sandbox(true)?;

    let script: Thread = lua
        .load(
            r#"
            assert(not pcall(fail), "a Rust error must reach pcall")
            assert(not pcall(function() math.pi = 3 end), "libraries must be read-only")
            local co = coroutine.create(function(n)
                local m = coroutine.yield(double(n))
                coroutine.yield(m + 1)
                return "done"
            end)
            local _, a = coroutine.resume(co, 21)
            local _, b = coroutine.resume(co, 99)
            coroutine.yield(a)
            coroutine.yield(b)
            local _, c = coroutine.resume(co)
            return c
            "#,
        )
        .into_function()
        .and_then(|f| lua.create_thread(f))?;

    // The host drives the script tick by tick, as a game would.
    let a: i32 = script.resume(())?;
    let b: i32 = script.resume(())?;
    let c: String = script.resume(())?;
    Ok(format!("{a},{b},{c}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn luau_runs_the_smoke_script() {
        assert_eq!(super::smoke_test().as_deref(), Ok("42,100,done"));
    }
}
