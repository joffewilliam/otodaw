import { test } from "node:test";
import assert from "node:assert/strict";
import { addressOk, noAddress, updateDialog } from "../src/updates/model.ts";

test("a newer version offers Install; the newest says so", () => {
  assert.deepEqual(updateDialog({ current: "0.1.0", version: "0.1.1", notes: null }), {
    title: "Update", text: "Music editor 0.1.1 is ready. You have 0.1.0.", install: true,
  });
  assert.equal(updateDialog({ current: "0.1.1", version: null, notes: null }).install, false);
  assert.match(updateDialog({ current: "0.1.1", version: null, notes: null }).text, /0\.1\.1 is the newest/);
});

test("no address is told apart from a failed check", () => {
  assert.equal(noAddress("No update address. Set one in Settings > General."), true);
  assert.equal(noAddress("Can't check for updates: connection refused"), false);
});

test("the address takes https, or http to this PC only", () => {
  for (const ok of ["", "https://updates.example.com/latest.json", "http://127.0.0.1:8765/latest.json", "http://localhost/x", "http://[::1]:9000/x"]) {
    assert.equal(addressOk(ok), true, ok);
  }
  for (const bad of ["http://example.com/latest.json", "http://127.0.0.1.example.com/x", "http://127.0.0.1:99999/x", "https://", "file:///C:/x", "https://u@host/x", "https://a b"]) {
    assert.equal(addressOk(bad), false, bad);
  }
});
