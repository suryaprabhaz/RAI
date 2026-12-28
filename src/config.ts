export type Theme = "dark" | "light";

export const LANGUAGES = [
  { code: "en-IN", label: "English / Hinglish / Tenglish" },
  { code: "hi-IN", label: "हिन्दी + English (Hinglish)" },
  { code: "te-IN", label: "తెలుగు + English (Tenglish)" },
  { code: "ta-IN", label: "தமிழ் (Tamil)" },
  { code: "kn-IN", label: "ಕನ್ನಡ (Kannada)" },
  { code: "ml-IN", label: "മലയാളം (Malayalam)" },
  { code: "bn-IN", label: "বাংলা (Bengali)" },
  { code: "mr-IN", label: "मराठी (Marathi)" },
  { code: "en-US", label: "English (US)" },
  { code: "es-ES", label: "Español" },
  { code: "fr-FR", label: "Français" },
];

export type ProviderPreset = {
  label: string;
  model: string;
  baseUrl: string;
  local?: boolean;
};

export const PROVIDERS: Record<string, ProviderPreset> = {
  chatgpt: {
    label: "ChatGPT account",
    model: "gpt-4o-mini",
    baseUrl: "https://api.openai.com/v1",
  },
  gemini: {
    label: "Google Gemini",
    model: "gemini-3.5-flash-lite",
    baseUrl: "https://generativelanguage.googleapis.com/v1beta",
  },
  anthropic: {
    label: "Anthropic Claude",
    model: "claude-sonnet-4-5",
    baseUrl: "https://api.anthropic.com/v1",
  },
  openai: {
    label: "OpenAI",
    model: "gpt-4o-mini",
    baseUrl: "https://api.openai.com/v1",
  },
  groq: {
    label: "Groq",
    model: "llama-3.1-8b-instant",
    baseUrl: "https://api.groq.com/openai/v1",
  },
  nvidia: {
    label: "NVIDIA NIM",
    model: "deepseek-ai/deepseek-v3.2",
    baseUrl: "https://integrate.api.nvidia.com/v1",
  },
  ollama: {
    label: "Ollama (local)",
    model: "llama3.2",
    baseUrl: "http://127.0.0.1:11434/v1",
    local: true,
  },
  lmstudio: {
    label: "LM Studio (local)",
    model: "local-model",
    baseUrl: "http://127.0.0.1:1234/v1",
    local: true,
  },
  custom: {
    label: "Custom OpenAI-compatible",
    model: "gpt-4o-mini",
    baseUrl: "",
  },
};

export function isLocalUrl(baseUrl: string): boolean {
  try {
    const url = new URL(baseUrl.trim());
    return ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
  } catch {
    return false;
  }
}

export function providerNeedsKey(provider: string, baseUrl: string): boolean {
  if (provider === "chatgpt") return false;
  if (provider === "ollama" || provider === "lmstudio") return false;
  return !isLocalUrl(baseUrl);
}

export function escapeHtml(value: string): string {
  return value.replace(/[&<>"']/g, (character) => {
    switch (character) {
      case "&":
        return "&amp;";
      case "<":
        return "&lt;";
      case ">":
        return "&gt;";
      case '"':
        return "&quot;";
      default:
        return "&#039;";
    }
  });
}
