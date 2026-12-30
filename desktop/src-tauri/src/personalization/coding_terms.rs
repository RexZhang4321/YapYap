//! Built-in programming terms sent as transcription keyword hints in coding apps.

pub(crate) fn is_coding_profile(profile: &str) -> bool {
    matches!(profile, "code" | "terminal" | "assistant")
}

/// Everyday programming terms that speech recognition commonly mishears or
/// mis-cases. Kept compact so user vocabulary always fits first within
/// `MAX_KEYWORDS`.
pub(crate) const TERMS: &[&str] = &[
    // Languages & runtimes
    "TypeScript",
    "JavaScript",
    "Node.js",
    "WebAssembly",
    "Kotlin",
    "SQL",
    "PostgreSQL",
    "SQLite",
    "GraphQL",
    // Frameworks & libraries
    "React",
    "Next.js",
    "Tauri",
    "Vite",
    "Vitest",
    "Playwright",
    "Tailwind",
    "FastAPI",
    "Supabase",
    "Redis",
    // Package managers, build & DevOps tools
    "npm",
    "pnpm",
    "esbuild",
    "webpack",
    "ESLint",
    "kubectl",
    "Kubernetes",
    "Docker",
    "Dockerfile",
    "Terraform",
    "GitHub",
    "GitLab",
    // Data formats, protocols & web standards
    "JSON",
    "YAML",
    "TOML",
    "OAuth",
    "JWT",
    "CORS",
    "gRPC",
    "WebSocket",
    "HTTPS",
    "REST",
    "UUID",
    "regex",
    // Systems, shell & runtime concepts
    "stdout",
    "stderr",
    "stdin",
    "localhost",
    "async",
    "await",
    // Common camelCase APIs & hooks
    "useEffect",
    "useState",
    "useMemo",
    "useCallback",
    "useRef",
    "localStorage",
    // Engineering acronyms & AI tooling
    "CI",
    "API",
    "CLI",
    "SDK",
    "LLM",
    "MCP",
    "OpenAI",
    "Codex",
    "Anthropic",
];
