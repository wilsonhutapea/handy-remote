import assert from "node:assert/strict";
import { engineLabel, formatLatency } from "./engineLabel";

assert.equal(
  engineLabel("openrouter.ai", "microsoft/mai-transcribe-2.5"),
  "microsoft/mai-transcribe-2.5 (OpenRouter)",
);
assert.equal(
  engineLabel("my-res.cognitiveservices.azure.com", "MAI-Transcribe-2.5"),
  "MAI-Transcribe-2.5 (Azure)",
);
assert.equal(engineLabel("192.168.1.20", "whisper"), "whisper (192.168.1.20)");
assert.equal(engineLabel("api.groq.com", null), "Groq");
assert.equal(engineLabel(null, "Parakeet V3"), "Parakeet V3");
assert.equal(engineLabel(null, null), null);

assert.equal(formatLatency(840, "en"), "840 ms");
assert.equal(formatLatency(1240, "en"), "1.24 s");
assert.equal(formatLatency(1240, "de"), "1,24 s");

console.log("engineLabel: all assertions passed");
