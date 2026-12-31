// The `wasi_snapshot_preview1` imports of the Luau C++ runtime (WASI libc),
// mapped by the import map in index.html. No filesystem, no environment:
// stdout and stderr go to the console.
let memory;

// The imports need the module's memory, and `main` (so the first calls) runs
// inside wasm-bindgen's `init()`: take it as soon as the module is instantiated.
for (const name of ["instantiate", "instantiateStreaming"]) {
  const native = WebAssembly[name];
  WebAssembly[name] = async (...args) => {
    const result = await native(...args);
    memory = (result.instance ?? result).exports?.memory ?? memory;
    return result;
  };
}

const OK = 0;
const BADF = 8;
const SPIPE = 70;
const view = () => new DataView(memory.buffer);

export function environ_sizes_get(countPtr, sizePtr) {
  view().setUint32(countPtr, 0, true);
  view().setUint32(sizePtr, 0, true);
  return OK;
}

export function environ_get() {
  return OK;
}

export function clock_time_get(id, _precision, timePtr) {
  const ms = id === 0 ? Date.now() : performance.now();
  view().setBigUint64(timePtr, BigInt(Math.round(ms * 1e6)), true);
  return OK;
}

export function fd_write(fd, iovs, iovsLen, writtenPtr) {
  if (fd !== 1 && fd !== 2) return BADF;
  const decoder = new TextDecoder();
  let text = "";
  let written = 0;
  for (let i = 0; i < iovsLen; i++) {
    const ptr = view().getUint32(iovs + i * 8, true);
    const len = view().getUint32(iovs + i * 8 + 4, true);
    text += decoder.decode(new Uint8Array(memory.buffer, ptr, len), { stream: true });
    written += len;
  }
  if (text) (fd === 1 ? console.log : console.error)(text);
  view().setUint32(writtenPtr, written, true);
  return OK;
}

export function fd_fdstat_get(fd, statPtr) {
  if (fd > 2) return BADF;
  new Uint8Array(memory.buffer, statPtr, 24).fill(0);
  view().setUint8(statPtr, 2); // character device
  return OK;
}

export function fd_close() {
  return OK;
}

export function fd_seek() {
  return SPIPE;
}

export function proc_exit(code) {
  throw new Error(`wasm exited with code ${code}`);
}
