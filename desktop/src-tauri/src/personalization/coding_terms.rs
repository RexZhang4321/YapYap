//! Built-in programming terms used as transcription keyword hints and
//! (for unambiguous terms only) local spelling restoration in coding apps.

pub(crate) struct CodingTerm {
    /// Canonical spelling sent to OpenAI as a keyword hint.
    pub keyword: &'static str,
    /// True only when the word itself is unambiguous enough to restore casing
    /// on the device. False for ordinary English words, lowercase-only terms,
    /// and CLI command names commonly typed in lowercase.
    pub local_casing: bool,
}

pub(crate) struct SpokenForm {
    /// Multi-word form speech recognition commonly outputs.
    pub heard: &'static str,
    /// Canonical spelling restored on the device in coding profiles.
    pub meant: &'static str,
}

pub(crate) fn is_coding_profile(profile: &str) -> bool {
    matches!(profile, "code" | "terminal" | "assistant")
}

/// Everyday programming terms that speech recognition commonly mishears or
/// mis-cases. Kept compact so user vocabulary always fits first within
/// `MAX_KEYWORDS`.
pub(crate) const TERMS: &[CodingTerm] = &[
    // Languages & runtimes
    CodingTerm {
        keyword: "TypeScript",
        local_casing: true,
    },
    CodingTerm {
        keyword: "JavaScript",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Node.js",
        local_casing: true,
    },
    CodingTerm {
        keyword: "WebAssembly",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Kotlin",
        local_casing: true,
    },
    CodingTerm {
        keyword: "SQL",
        local_casing: true,
    },
    CodingTerm {
        keyword: "PostgreSQL",
        local_casing: true,
    },
    CodingTerm {
        keyword: "SQLite",
        local_casing: true,
    },
    CodingTerm {
        keyword: "GraphQL",
        local_casing: true,
    },
    // Frameworks & libraries
    CodingTerm {
        keyword: "React",
        local_casing: false,
    },
    CodingTerm {
        keyword: "Next.js",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Tauri",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Vite",
        local_casing: false,
    },
    CodingTerm {
        keyword: "Vitest",
        local_casing: false,
    },
    CodingTerm {
        keyword: "Playwright",
        local_casing: false,
    },
    CodingTerm {
        keyword: "Tailwind",
        local_casing: false,
    },
    CodingTerm {
        keyword: "FastAPI",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Supabase",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Redis",
        local_casing: true,
    },
    // Package managers, build & DevOps tools
    CodingTerm {
        keyword: "npm",
        local_casing: false,
    },
    CodingTerm {
        keyword: "pnpm",
        local_casing: false,
    },
    CodingTerm {
        keyword: "esbuild",
        local_casing: false,
    },
    CodingTerm {
        keyword: "webpack",
        local_casing: false,
    },
    CodingTerm {
        keyword: "ESLint",
        local_casing: false,
    },
    CodingTerm {
        keyword: "kubectl",
        local_casing: false,
    },
    CodingTerm {
        keyword: "Kubernetes",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Docker",
        local_casing: false,
    },
    CodingTerm {
        keyword: "Dockerfile",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Terraform",
        local_casing: false,
    },
    CodingTerm {
        keyword: "GitHub",
        local_casing: true,
    },
    CodingTerm {
        keyword: "GitLab",
        local_casing: true,
    },
    // Data formats, protocols & web standards
    CodingTerm {
        keyword: "JSON",
        local_casing: true,
    },
    CodingTerm {
        keyword: "YAML",
        local_casing: true,
    },
    CodingTerm {
        keyword: "TOML",
        local_casing: true,
    },
    CodingTerm {
        keyword: "OAuth",
        local_casing: true,
    },
    CodingTerm {
        keyword: "JWT",
        local_casing: true,
    },
    CodingTerm {
        keyword: "CORS",
        local_casing: true,
    },
    CodingTerm {
        keyword: "gRPC",
        local_casing: true,
    },
    CodingTerm {
        keyword: "WebSocket",
        local_casing: true,
    },
    CodingTerm {
        keyword: "HTTPS",
        local_casing: true,
    },
    CodingTerm {
        keyword: "REST",
        local_casing: false,
    },
    CodingTerm {
        keyword: "UUID",
        local_casing: true,
    },
    CodingTerm {
        keyword: "regex",
        local_casing: false,
    },
    // Systems, shell & runtime concepts
    CodingTerm {
        keyword: "stdout",
        local_casing: false,
    },
    CodingTerm {
        keyword: "stderr",
        local_casing: false,
    },
    CodingTerm {
        keyword: "stdin",
        local_casing: false,
    },
    CodingTerm {
        keyword: "localhost",
        local_casing: false,
    },
    CodingTerm {
        keyword: "async",
        local_casing: false,
    },
    CodingTerm {
        keyword: "await",
        local_casing: false,
    },
    // Common camelCase APIs & hooks
    CodingTerm {
        keyword: "useEffect",
        local_casing: true,
    },
    CodingTerm {
        keyword: "useState",
        local_casing: true,
    },
    CodingTerm {
        keyword: "useMemo",
        local_casing: true,
    },
    CodingTerm {
        keyword: "useCallback",
        local_casing: true,
    },
    CodingTerm {
        keyword: "useRef",
        local_casing: true,
    },
    CodingTerm {
        keyword: "localStorage",
        local_casing: true,
    },
    // Engineering acronyms & AI tooling
    CodingTerm {
        keyword: "CI",
        local_casing: false,
    },
    CodingTerm {
        keyword: "API",
        local_casing: true,
    },
    CodingTerm {
        keyword: "CLI",
        local_casing: true,
    },
    CodingTerm {
        keyword: "SDK",
        local_casing: true,
    },
    CodingTerm {
        keyword: "LLM",
        local_casing: true,
    },
    CodingTerm {
        keyword: "MCP",
        local_casing: true,
    },
    CodingTerm {
        keyword: "OpenAI",
        local_casing: true,
    },
    CodingTerm {
        keyword: "Codex",
        local_casing: false,
    },
    CodingTerm {
        keyword: "Anthropic",
        local_casing: true,
    },
];

/// Multi-word forms that speech recognition commonly splits and whose meaning
/// is unambiguous in coding apps. Intentionally omits phrases that appear in
/// ordinary technical prose (such as "use state", "use callback", "use ref").
pub(crate) const SPOKEN_FORMS: &[SpokenForm] = &[
    // Compound technology names that ASR often splits; none are English phrases.
    SpokenForm {
        heard: "type script",
        meant: "TypeScript",
    },
    SpokenForm {
        heard: "java script",
        meant: "JavaScript",
    },
    SpokenForm {
        heard: "git hub",
        meant: "GitHub",
    },
    SpokenForm {
        heard: "git lab",
        meant: "GitLab",
    },
    SpokenForm {
        heard: "graph ql",
        meant: "GraphQL",
    },
    SpokenForm {
        heard: "web socket",
        meant: "WebSocket",
    },
    SpokenForm {
        heard: "fast api",
        meant: "FastAPI",
    },
    SpokenForm {
        heard: "postgre sql",
        meant: "PostgreSQL",
    },
    SpokenForm {
        heard: "open ai",
        meant: "OpenAI",
    },
    // Dot-qualified JS runtime/framework names spoken without the dot.
    SpokenForm {
        heard: "next js",
        meant: "Next.js",
    },
    SpokenForm {
        heard: "node js",
        meant: "Node.js",
    },
    // Single technical identifiers never meant as two separate words in coding apps.
    SpokenForm {
        heard: "local host",
        meant: "localhost",
    },
    SpokenForm {
        heard: "kube ctl",
        meant: "kubectl",
    },
    // React hooks whose two-word forms are not ordinary English phrases
    // (prose uses "side effect", not "use effect"; "use memo" is React-specific).
    SpokenForm {
        heard: "use effect",
        meant: "useEffect",
    },
    SpokenForm {
        heard: "use memo",
        meant: "useMemo",
    },
];
