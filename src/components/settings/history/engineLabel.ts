/** Brand names for transcription servers Handy recognizes by host. */
const KNOWN_HOSTS: { matches: (host: string) => boolean; name: string }[] = [
  { matches: (h) => h === "openrouter.ai", name: "OpenRouter" },
  {
    matches: (h) => h.endsWith(".azure.com") || h.endsWith(".microsoft.com"),
    name: "Azure",
  },
  { matches: (h) => h === "api.openai.com", name: "OpenAI" },
  { matches: (h) => h === "api.groq.com", name: "Groq" },
];

/**
 * What transcribed an entry: "Model (Brand)" for a server, with its bare host
 * when the brand is unknown, or the local model's name. `null` when not recorded.
 */
export function engineLabel(
  host: string | null,
  model: string | null,
): string | null {
  if (!host) return model;
  const normalized = host.toLowerCase();
  const server = KNOWN_HOSTS.find((k) => k.matches(normalized))?.name ?? host;
  return model ? `${model} (${server})` : server;
}

/** Latency as "840 ms" under a second, else "1.24 s". */
export function formatLatency(ms: number, locale: string): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const seconds = (ms / 1000).toLocaleString(locale, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
  return `${seconds} s`;
}
