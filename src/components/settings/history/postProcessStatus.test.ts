import assert from "node:assert/strict";
import { postProcessStatus } from "./postProcessStatus";

const raw = {
  transcription_text: "um hi there",
  post_processed_text: null,
  post_process_requested: false,
  post_process_model: null,
  post_process_ms: null,
};

assert.equal(postProcessStatus(raw), null);

assert.deepEqual(
  postProcessStatus({
    ...raw,
    post_process_requested: true,
    post_processed_text: "Hi there.",
    post_process_model: "gpt-4.1-mini",
    post_process_ms: 620,
  }),
  { kind: "cleaned", text: "Hi there.", model: "gpt-4.1-mini", ms: 620 },
);

// Entries saved before the model was recorded still show as cleaned.
assert.deepEqual(
  postProcessStatus({
    ...raw,
    post_process_requested: true,
    post_processed_text: "Hi there.",
  }),
  { kind: "cleaned", text: "Hi there.", model: null, ms: null },
);

assert.deepEqual(
  postProcessStatus({
    ...raw,
    post_process_requested: true,
    post_process_ms: 30000,
  }),
  { kind: "failed", ms: 30000 },
);

// A failed transcription had nothing to clean.
assert.equal(
  postProcessStatus({
    ...raw,
    transcription_text: "",
    post_process_requested: true,
  }),
  null,
);

console.log("postProcessStatus: all assertions passed");
