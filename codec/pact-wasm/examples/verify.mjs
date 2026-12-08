// Smoke-test the compiled pact-wasm module.
//
//   node codec/pact-wasm/examples/verify.mjs
//   node codec/pact-wasm/examples/verify.mjs --pack P --sidecar S --expected E
//   node codec/pact-wasm/examples/verify.mjs --zip bundle.zip --expected E
//
// Defaults to the golden commit_event example. Validates the raw pack+sidecar
// path and, when given, the ZIP bundle path.
import fs from "node:fs";

const wasmPath = "codec/pact-wasm/target/wasm32-unknown-unknown/release/pact_wasm.wasm";

function arg(name, fallback) {
  const i = process.argv.indexOf(name);
  if (i === -1) return fallback;
  return process.argv[i + 1];
}

const packPath = arg("--pack", "examples/commit_event/commit_event.pact");
const sidePath = arg("--sidecar", "examples/commit_event/sha_sidecar.bin");
const expectedPath = arg("--expected", "examples/commit_event/commit_event.min.json");
const zipPath = arg("--zip", null);

const wasm = fs.readFileSync(wasmPath);
const { instance } = await WebAssembly.instantiate(wasm, {});
const e = instance.exports;

const dec = new TextDecoder();

function copyIn(bytes) {
  const ptr = e.pact_alloc(bytes.length >>> 0);
  new Uint8Array(e.memory.buffer, ptr, bytes.length).set(bytes);
  return ptr;
}
function readOut(ptr, len) {
  return new Uint8Array(e.memory.buffer, ptr, len).slice();
}

const pack = fs.readFileSync(packPath);
const side = fs.readFileSync(sidePath);
let expected = fs.readFileSync(expectedPath);
while (expected.length && (expected[expected.length - 1] === 0x0a || expected[expected.length - 1] === 0x0d)) {
  expected = expected.subarray(0, expected.length - 1);
}
const expectedBuf = Buffer.from(expected);

const packPtr = copyIn(pack);
const sidePtr = copyIn(side);

const needScratch = e.pact_scratch_len(packPtr, pack.length);
console.log("scratch_u32_slots =", needScratch);

const outPtr = e.pact_alloc(expected.length >>> 0);
const n = e.pact_restore_pack(packPtr, pack.length, sidePtr, side.length, outPtr, expected.length);
const out = Buffer.from(readOut(outPtr, n));
const okRaw = n === expected.length && out.compare(expectedBuf) === 0;
console.log("raw restore bytes =", n, "match =", okRaw);

let okZip = null;
if (zipPath) {
  const zip = fs.readFileSync(zipPath);
  const zipPtr = copyIn(zip);
  const need = e.pact_canonical_len(zipPtr, zip.length);
  console.log("zip canonical_len =", need);
  const zOutPtr = e.pact_alloc(need >>> 0);
  const zn = e.pact_restore_zip(zipPtr, zip.length, zOutPtr, need);
  const zOut = Buffer.from(readOut(zOutPtr, zn));
  okZip = zn === expected.length && zOut.compare(expectedBuf) === 0;
  console.log("zip restore bytes =", zn, "match =", okZip);
}

if (!okRaw || okZip === false) {
  process.exit(1);
}
console.log("PACT-WASM OK", dec.decode(out.subarray(0, 40)), "...");
