//! Embedded CFDocs catalog (972 tags & functions) plus CFML scopes,
//! CGI variables, keywords, data types, and docblock tags.

use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

const CFDOCS_RAW: &str = include_str!("../data/cfdocs.json");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CfmlEngine {
    #[default]
    All,
    ColdFusion,
    Lucee,
    Railo,
    OpenBD,
}

impl CfmlEngine {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "coldfusion" | "adobe" => Self::ColdFusion,
            "lucee" => Self::Lucee,
            "railo" => Self::Railo,
            "openbd" => Self::OpenBD,
            _ => Self::All,
        }
    }

    pub fn key(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::ColdFusion => Some("coldfusion"),
            Self::Lucee => Some("lucee"),
            Self::Railo => Some("railo"),
            Self::OpenBD => Some("openbd"),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct CfDocParam {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "t", default = "default_any")]
    pub param_type: String,
    #[serde(rename = "r", default)]
    pub required: bool,
    #[serde(rename = "d", default)]
    pub default_value: String,
    #[serde(rename = "v", default)]
    pub values: Vec<String>,
    #[serde(rename = "desc", default)]
    pub description: String,
}

fn default_any() -> String {
    "any".to_owned()
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CfDocEngineInfo {
    #[serde(rename = "mv", default)]
    pub minimum_version: String,
    #[serde(rename = "dep", default)]
    pub deprecated: String,
    #[serde(rename = "rem", default)]
    pub removed: String,
    #[serde(rename = "docs", default)]
    pub docs: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CfDocMemberDetails {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "t", default)]
    pub receiver_type: String,
    #[serde(rename = "r", default)]
    pub returns: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CfDocEntry {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "t")]
    pub entry_type: String,
    #[serde(rename = "syn", default)]
    pub syntax: String,
    #[serde(rename = "scr", default)]
    pub script: String,
    #[serde(rename = "mem", default)]
    pub member: String,
    #[serde(rename = "ret", default)]
    pub returns: String,
    #[serde(rename = "desc", default)]
    pub description: String,
    #[serde(rename = "disc", default)]
    pub discouraged: String,
    #[serde(rename = "p", default)]
    pub params: Vec<CfDocParam>,
    #[serde(rename = "e", default)]
    pub engines: HashMap<String, CfDocEngineInfo>,
    #[serde(rename = "md", default)]
    pub member_details: Option<CfDocMemberDetails>,
}

impl CfDocEntry {
    pub fn is_tag(&self) -> bool {
        self.entry_type == "tag"
    }

    pub fn is_function(&self) -> bool {
        self.entry_type == "function"
    }

    pub fn supports_engine(&self, engine: CfmlEngine) -> bool {
        let Some(key) = engine.key() else {
            return true;
        };
        if self.engines.is_empty() {
            return true;
        }
        self.engines.contains_key(key)
    }

    pub fn cfdocs_url(&self) -> String {
        format!("https://cfdocs.org/{}", self.name.to_ascii_lowercase())
    }

    pub fn engine_docs_url(&self, engine: CfmlEngine) -> Option<&str> {
        let order: &[&str] = match engine {
            CfmlEngine::ColdFusion => &["coldfusion", "lucee"],
            CfmlEngine::Lucee => &["lucee", "coldfusion"],
            CfmlEngine::Railo => &["railo", "lucee", "coldfusion"],
            CfmlEngine::OpenBD => &["openbd", "coldfusion"],
            CfmlEngine::All => &["coldfusion", "lucee", "railo", "openbd"],
        };
        for k in order {
            if let Some(info) = self.engines.get(*k)
                && !info.docs.is_empty()
            {
                return Some(&info.docs);
            }
        }
        None
    }

    pub fn signature_label(&self) -> String {
        let params: Vec<String> = self
            .params
            .iter()
            .map(|p| {
                let mut s = if p.param_type.is_empty() {
                    p.name.clone()
                } else {
                    format!("{} {}", p.param_type, p.name)
                };
                if !p.required {
                    s = format!("[{s}]");
                }
                s
            })
            .collect();
        let ret = if self.returns.is_empty() {
            String::new()
        } else {
            format!(": {}", self.returns)
        };
        format!("{}({}){}", self.name, params.join(", "), ret)
    }

    pub fn has_body_tag(&self) -> bool {
        if !self.is_tag() {
            return false;
        }
        let lower = self.name.to_ascii_lowercase();
        if NON_CLOSING_CFML_TAGS.contains(&lower.as_str()) {
            return false;
        }
        let close = format!("</{lower}>");
        self.syntax.to_ascii_lowercase().contains(&close)
            || !NON_CLOSING_CFML_TAGS.contains(&lower.as_str())
    }
}

pub struct CfDocsCatalog {
    pub entries: Vec<CfDocEntry>,
    tags_by_name: HashMap<String, usize>,
    functions_by_name: HashMap<String, usize>,
    member_by_name: HashMap<String, Vec<usize>>,
}

static CATALOG: OnceLock<CfDocsCatalog> = OnceLock::new();

pub fn catalog() -> &'static CfDocsCatalog {
    CATALOG.get_or_init(|| {
        let entries: Vec<CfDocEntry> =
            serde_json::from_str(CFDOCS_RAW).expect("embedded cfdocs.json must be valid JSON");
        let mut tags_by_name = HashMap::new();
        let mut functions_by_name = HashMap::new();
        let mut member_by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, entry) in entries.iter().enumerate() {
            let lower = entry.name.to_ascii_lowercase();
            if entry.is_tag() {
                tags_by_name.insert(lower, idx);
            } else if entry.is_function() {
                functions_by_name.insert(lower, idx);
                if let Some(md) = &entry.member_details {
                    member_by_name
                        .entry(md.name.to_ascii_lowercase())
                        .or_default()
                        .push(idx);
                }
            }
        }
        CfDocsCatalog {
            entries,
            tags_by_name,
            functions_by_name,
            member_by_name,
        }
    })
}

impl CfDocsCatalog {
    pub fn get_tag(&self, name: &str) -> Option<&CfDocEntry> {
        self.tags_by_name
            .get(&name.to_ascii_lowercase())
            .map(|&idx| &self.entries[idx])
    }

    pub fn get_function(&self, name: &str) -> Option<&CfDocEntry> {
        self.functions_by_name
            .get(&name.to_ascii_lowercase())
            .map(|&idx| &self.entries[idx])
    }

    pub fn get_any(&self, name: &str) -> Option<&CfDocEntry> {
        self.get_function(name).or_else(|| self.get_tag(name))
    }

    pub fn get_member_functions(&self, member_name: &str) -> Vec<&CfDocEntry> {
        self.member_by_name
            .get(&member_name.to_ascii_lowercase())
            .map(|indices| indices.iter().map(|&i| &self.entries[i]).collect())
            .unwrap_or_default()
    }

    pub fn all_tags(&self) -> impl Iterator<Item = &CfDocEntry> {
        self.entries.iter().filter(|e| e.is_tag())
    }

    pub fn all_functions(&self) -> impl Iterator<Item = &CfDocEntry> {
        self.entries.iter().filter(|e| e.is_function())
    }

    pub fn all_member_functions(&self) -> impl Iterator<Item = (&CfDocMemberDetails, &CfDocEntry)> {
        self.entries
            .iter()
            .filter_map(|e| e.member_details.as_ref().map(|md| (md, e)))
    }
}

pub struct StaticEntry {
    pub name: &'static str,
    pub detail: &'static str,
    pub description: &'static str,
}

pub const SCOPES: &[StaticEntry] = &[
    StaticEntry {
        name: "application",
        detail: "Application scope",
        description: "Contains variables shared across the entire ColdFusion application.",
    },
    StaticEntry {
        name: "arguments",
        detail: "Arguments scope",
        description: "Contains variables passed into a function.",
    },
    StaticEntry {
        name: "attributes",
        detail: "Attributes scope",
        description: "Contains values passed into a custom tag via attributes.",
    },
    StaticEntry {
        name: "caller",
        detail: "Caller scope",
        description: "Accesses the calling page's Variables scope inside a custom tag.",
    },
    StaticEntry {
        name: "cffile",
        detail: "CFFILE scope",
        description: "Contains status metadata created by a `<cffile>` operation.",
    },
    StaticEntry {
        name: "cgi",
        detail: "CGI scope",
        description: "Contains Common Gateway Interface environment variables for the current request.",
    },
    StaticEntry {
        name: "client",
        detail: "Client scope",
        description: "Stores long-lived client-specific variables.",
    },
    StaticEntry {
        name: "cookie",
        detail: "Cookie scope",
        description: "Contains HTTP cookies sent by the client browser.",
    },
    StaticEntry {
        name: "flash",
        detail: "Flash scope",
        description: "Contains variables passed from Flash Remoting / Flex.",
    },
    StaticEntry {
        name: "form",
        detail: "Form scope",
        description: "Contains variables submitted via an HTTP POST form.",
    },
    StaticEntry {
        name: "local",
        detail: "Local scope",
        description: "Contains variables local to the currently executing function.",
    },
    StaticEntry {
        name: "request",
        detail: "Request scope",
        description: "Contains variables shared across the duration of a single HTTP request.",
    },
    StaticEntry {
        name: "server",
        detail: "Server scope",
        description: "Contains server-wide variables and ColdFusion/Lucee engine metadata.",
    },
    StaticEntry {
        name: "session",
        detail: "Session scope",
        description: "Contains variables persisted for a single user session.",
    },
    StaticEntry {
        name: "static",
        detail: "Static scope",
        description: "Accesses static fields and methods of a component (Lucee 5+ / CF 2021+).",
    },
    StaticEntry {
        name: "this",
        detail: "This scope",
        description: "Public instance scope of the current component.",
    },
    StaticEntry {
        name: "thistag",
        detail: "ThisTag scope",
        description: "Metadata for a custom tag execution (ExecutionMode, HasEndTag, GeneratedContent).",
    },
    StaticEntry {
        name: "thread",
        detail: "Thread scope",
        description: "Contains status and metadata for threads spawned via `<cfthread>`.",
    },
    StaticEntry {
        name: "url",
        detail: "URL scope",
        description: "Contains query-string parameters passed in the request URL.",
    },
    StaticEntry {
        name: "variables",
        detail: "Variables scope",
        description: "Default page-level or private component instance scope.",
    },
];

pub fn find_scope(name: &str) -> Option<&'static StaticEntry> {
    SCOPES
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
}

pub const CGI_VARIABLES: &[StaticEntry] = &[
    StaticEntry { name: "AUTH_PASSWORD", detail: "CGI.AUTH_PASSWORD", description: "Password supplied for Basic HTTP authentication." },
    StaticEntry { name: "AUTH_TYPE", detail: "CGI.AUTH_TYPE", description: "Authentication method used to validate the user." },
    StaticEntry { name: "AUTH_USER", detail: "CGI.AUTH_USER", description: "Authenticated username." },
    StaticEntry { name: "CERT_COOKIE", detail: "CGI.CERT_COOKIE", description: "Unique ID for client SSL certificate." },
    StaticEntry { name: "CERT_FLAGS", detail: "CGI.CERT_FLAGS", description: "Client certificate validation flags." },
    StaticEntry { name: "CERT_ISSUER", detail: "CGI.CERT_ISSUER", description: "Issuer field of client certificate." },
    StaticEntry { name: "CERT_KEYSIZE", detail: "CGI.CERT_KEYSIZE", description: "SSL connection key size in bits." },
    StaticEntry { name: "CERT_SECRETKEYSIZE", detail: "CGI.CERT_SECRETKEYSIZE", description: "Server certificate private key size in bits." },
    StaticEntry { name: "CERT_SERIALNUMBER", detail: "CGI.CERT_SERIALNUMBER", description: "Serial number of client certificate." },
    StaticEntry { name: "CERT_SERVER_ISSUER", detail: "CGI.CERT_SERVER_ISSUER", description: "Issuer field of server certificate." },
    StaticEntry { name: "CERT_SERVER_SUBJECT", detail: "CGI.CERT_SERVER_SUBJECT", description: "Subject field of server certificate." },
    StaticEntry { name: "CERT_SUBJECT", detail: "CGI.CERT_SUBJECT", description: "Subject field of client certificate." },
    StaticEntry { name: "CF_TEMPLATE_PATH", detail: "CGI.CF_TEMPLATE_PATH", description: "Full physical path of the requested CFML template." },
    StaticEntry { name: "CONTENT_LENGTH", detail: "CGI.CONTENT_LENGTH", description: "Length of the HTTP request body in bytes." },
    StaticEntry { name: "CONTENT_TYPE", detail: "CGI.CONTENT_TYPE", description: "MIME content type of the HTTP request body." },
    StaticEntry { name: "CONTEXT_PATH", detail: "CGI.CONTEXT_PATH", description: "Servlet context path prefix." },
    StaticEntry { name: "GATEWAY_INTERFACE", detail: "CGI.GATEWAY_INTERFACE", description: "CGI specification revision." },
    StaticEntry { name: "HTTP_ACCEPT", detail: "CGI.HTTP_ACCEPT", description: "Media types accepted by the client." },
    StaticEntry { name: "HTTP_ACCEPT_ENCODING", detail: "CGI.HTTP_ACCEPT_ENCODING", description: "Content encodings accepted by the client." },
    StaticEntry { name: "HTTP_ACCEPT_LANGUAGE", detail: "CGI.HTTP_ACCEPT_LANGUAGE", description: "Languages preferred by the client." },
    StaticEntry { name: "HTTP_CONNECTION", detail: "CGI.HTTP_CONNECTION", description: "HTTP Connection header value." },
    StaticEntry { name: "HTTP_COOKIE", detail: "CGI.HTTP_COOKIE", description: "Raw Cookie header sent by the client." },
    StaticEntry { name: "HTTP_HOST", detail: "CGI.HTTP_HOST", description: "Host header sent by the client." },
    StaticEntry { name: "HTTP_IF_MODIFIED_SINCE", detail: "CGI.HTTP_IF_MODIFIED_SINCE", description: "If-Modified-Since header value." },
    StaticEntry { name: "HTTP_REFERER", detail: "CGI.HTTP_REFERER", description: "Referring URL that linked to this request." },
    StaticEntry { name: "HTTP_USER_AGENT", detail: "CGI.HTTP_USER_AGENT", description: "Client browser or HTTP user agent string." },
    StaticEntry { name: "HTTP_URL", detail: "CGI.HTTP_URL", description: "Full request URL." },
    StaticEntry { name: "HTTPS", detail: "CGI.HTTPS", description: "'on' if the request used HTTPS, otherwise 'off'." },
    StaticEntry { name: "HTTPS_KEYSIZE", detail: "CGI.HTTPS_KEYSIZE", description: "SSL encryption key bit length." },
    StaticEntry { name: "HTTPS_SECRETKEYSIZE", detail: "CGI.HTTPS_SECRETKEYSIZE", description: "Server private key bit length." },
    StaticEntry { name: "HTTPS_SERVER_ISSUER", detail: "CGI.HTTPS_SERVER_ISSUER", description: "Server certificate issuer." },
    StaticEntry { name: "HTTPS_SERVER_SUBJECT", detail: "CGI.HTTPS_SERVER_SUBJECT", description: "Server certificate subject." },
    StaticEntry { name: "LOCAL_ADDR", detail: "CGI.LOCAL_ADDR", description: "Server IP address that accepted the request." },
    StaticEntry { name: "PATH_INFO", detail: "CGI.PATH_INFO", description: "Extra path info after the script name." },
    StaticEntry { name: "PATH_TRANSLATED", detail: "CGI.PATH_TRANSLATED", description: "Physical path corresponding to PATH_INFO." },
    StaticEntry { name: "QUERY_STRING", detail: "CGI.QUERY_STRING", description: "URL query string after '?'." },
    StaticEntry { name: "REMOTE_ADDR", detail: "CGI.REMOTE_ADDR", description: "IP address of the remote client." },
    StaticEntry { name: "REMOTE_HOST", detail: "CGI.REMOTE_HOST", description: "Hostname of the remote client." },
    StaticEntry { name: "REMOTE_IDENT", detail: "CGI.REMOTE_IDENT", description: "Remote user identity via RFC 931." },
    StaticEntry { name: "REMOTE_USER", detail: "CGI.REMOTE_USER", description: "Authenticated remote username." },
    StaticEntry { name: "REQUEST_METHOD", detail: "CGI.REQUEST_METHOD", description: "HTTP method (GET, POST, PUT, DELETE, etc.)." },
    StaticEntry { name: "REQUEST_URI", detail: "CGI.REQUEST_URI", description: "URI requested by the client." },
    StaticEntry { name: "SCRIPT_NAME", detail: "CGI.SCRIPT_NAME", description: "Virtual path to the executing CFML template." },
    StaticEntry { name: "SERVER_NAME", detail: "CGI.SERVER_NAME", description: "Server hostname or IP address." },
    StaticEntry { name: "SERVER_PORT", detail: "CGI.SERVER_PORT", description: "TCP port on which the request was received." },
    StaticEntry { name: "SERVER_PORT_SECURE", detail: "CGI.SERVER_PORT_SECURE", description: "1 if handled on secure port, 0 otherwise." },
    StaticEntry { name: "SERVER_PROTOCOL", detail: "CGI.SERVER_PROTOCOL", description: "HTTP protocol version (e.g. HTTP/1.1)." },
    StaticEntry { name: "SERVER_SOFTWARE", detail: "CGI.SERVER_SOFTWARE", description: "Web server software name and version." },
    StaticEntry { name: "WEB_SERVER_API", detail: "CGI.WEB_SERVER_API", description: "Web server API name." },
];

pub fn find_cgi_var(name: &str) -> Option<&'static StaticEntry> {
    CGI_VARIABLES
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
}

pub const DATA_TYPES: &[&str] = &[
    "any",
    "array",
    "binary",
    "boolean",
    "component",
    "date",
    "function",
    "guid",
    "numeric",
    "query",
    "string",
    "struct",
    "uuid",
    "variablename",
    "void",
    "xml",
];

pub const KEYWORDS: &[&str] = &[
    "abstract",
    "abort",
    "accessors",
    "break",
    "case",
    "catch",
    "component",
    "continue",
    "default",
    "do",
    "else",
    "exist",
    "extends",
    "final",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "include",
    "initmethod",
    "interface",
    "lock",
    "new",
    "output",
    "package",
    "pageencoding",
    "param",
    "persistent",
    "private",
    "property",
    "public",
    "remote",
    "required",
    "rethrow",
    "return",
    "savecontent",
    "static",
    "switch",
    "thread",
    "throw",
    "transaction",
    "try",
    "var",
    "while",
];

pub const WORD_OPERATORS: &[&str] = &[
    "and", "or", "not", "xor", "mod", "eq", "neq", "gt", "gte", "lt", "lte", "is", "contains",
    "ct", "nct", "eqv", "imp",
];

pub const ATOMS: &[&str] = &["true", "false", "null", "yes", "no"];

pub const NON_CLOSING_CFML_TAGS: &[&str] = &[
    "cfabort",
    "cfajaximport",
    "cfajaxproxy",
    "cfapplication",
    "cfargument",
    "cfassociate",
    "cfbreak",
    "cfcache",
    "cfchartdata",
    "cfcollection",
    "cfcontent",
    "cfcontinue",
    "cfcookie",
    "cfdbinfo",
    "cfdirectory",
    "cfdump",
    "cfelse",
    "cfelseif",
    "cferror",
    "cfexecute",
    "cffeed",
    "cfexit",
    "cffile",
    "cfflush",
    "cfheader",
    "cfhtmlbody",
    "cfhtmlhead",
    "cfhttpparam",
    "cfimage",
    "cfimport",
    "cfinclude",
    "cfindex",
    "cfinput",
    "cfinsert",
    "cfinvokeargument",
    "cflocation",
    "cflog",
    "cfloginuser",
    "cflogout",
    "cfmailparam",
    "cfmodule",
    "cfobject",
    "cfobjectcache",
    "cfpageencoding",
    "cfparam",
    "cfpop",
    "cfprocparam",
    "cfprocresult",
    "cfproperty",
    "cfqueryparam",
    "cfregistry",
    "cfreportparam",
    "cfrethrow",
    "cfretry",
    "cfreturn",
    "cfschedule",
    "cfsearch",
    "cfset",
    "cfsetting",
    "cfsleep",
    "cfspreadsheet",
    "cfthrow",
    "cfupdate",
    "cfwddx",
    "cfzipparam",
];

/// Tags whose end tag is optional: `<cfhttp>` without a body is perfectly legal, yet
/// `</cfhttp>` is written just as often to wrap `<cfhttpparam>` children. The same goes for
/// `<cfftp>`, which is written both as `<cfftp …>` and `<cfftp … />`. They are tracked like
/// any other container so a written end tag finds its opener, but a *missing* one is never
/// reported — leaving them in [`NON_CLOSING_CFML_TAGS`] would make the written end tag
/// "unexpected", and removing them without this list would make the omitted one "unclosed".
pub const OPTIONAL_CLOSING_CFML_TAGS: &[&str] = &["cfhttp", "cfftp", "cfprocessingdirective"];

pub const HTML_VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
    "source", "track", "wbr",
];

pub const DOCBLOCK_TAGS: &[(&str, &str)] = &[
    ("hint", "Short description of the component, function, or property"),
    ("description", "Detailed documentation description"),
    ("param", "Document a function parameter: @param name description"),
    ("return", "Document the function return value"),
    ("returns", "Document the function return value"),
    ("throws", "Document exceptions thrown by this function"),
    ("access", "Function visibility (public, private, package, remote)"),
    ("output", "Whether the function permits output (true/false)"),
    ("deprecated", "Mark as deprecated with explanation"),
    ("example", "Usage example"),
    ("see", "Cross-reference to another symbol or URL"),
    ("since", "Version in which this symbol was introduced"),
];
