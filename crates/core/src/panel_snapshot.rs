//! Everything the panel shows, in the file the panel reads: entries parsed back from the menu rows, the module
//! options with each module's connection page, the range options and the dashboard.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;
use regex::Regex;

use crate::background::RESOURCE_CACHES;
use crate::claude_subscription::{self, SNAPSHOT_FILE};
use crate::client_accounts::qoder;
use crate::dashboard::{Selected, summary_cost_value, summary_usage};
use crate::files::paths;
use crate::json::{Json, Object};
use crate::more_rows::{update_attention_count, version_tuple};
use crate::opencodex::ENDPOINTS;
use crate::rows::{FALLBACK_SEPARATOR, GAUGE_FIELD};
use crate::runtime::{self, PRODUCT, RANGES, Runtime, now};
use crate::{catalog, claude_app, cursor, object, preferences, py};

pub(crate) type WidgetTodayBreakdown = (i64, Vec<(String, String, Object)>, bool);

pub const MENU_BAR_LABELS: [(&str, &str); 3] =
    [("none", "只显示星星"), ("cost", "今天的 API 估算"), ("quota", "最紧张的订阅额度")];

/// The file browser's name where the user will look for it.
pub const REVEAL_LABEL: &str = if cfg!(windows) { "在资源管理器中打开" } else { "在 Finder 中打开" };

fn action(parts: &[&str]) -> Json {
    Json::Array(parts.iter().map(|part| Json::from(*part)).collect())
}

fn leaf(label: &str) -> Json {
    object! { "label" => label, "children" => Json::Array(vec![]) }.into()
}

fn separator() -> Json {
    object! { "label" => "", "separator" => true, "children" => Json::Array(vec![]) }.into()
}

/// How long the answer to 重新查找 shows on its row: long enough to read on coming back to the page.
const LOOKED_FOR: f64 = 600.0;

/// 重新查找 on a tool's page, telling right there what the last look found: on the homepage now (green), or what to
/// do next (orange).
fn look_again(key: &str, check: Option<&Json>) -> Json {
    let mut row = object! { "action" => action(&["detect-source", key]) };
    match check {
        Some(check) if check.get("found").is_some_and(Json::is_truthy) => {
            row.insert("statusLight", "ok");
            let added = check.get("added").is_some_and(Json::is_truthy);
            row.insert("detail", if added { "刚才找到了，已加到主页" } else { "刚才找到了，已在主页上" });
        }
        Some(_) => {
            row.insert("statusLight", "issue");
            row.insert("detail", "刚才没找到：装好、用过一次后再查，或选记录目录");
        }
        None => {
            row.insert("symbol", "sparkle.magnifyingglass");
        }
    }
    with("重新查找", row)
}

/// A path or address the panel shows exactly as written: `verbatim` keeps it from 繁體中文 and English (LANG-1).
fn location_entry(label: &str, paths: &[String]) -> Json {
    object! { "label" => label, "detail" => paths.join("\n"), "verbatim" => true, "children" => Json::Array(vec![]) }
        .into()
}

fn with(label: &str, fields: Object) -> Json {
    let mut entry = object! { "label" => label };
    for (key, value) in fields.iter() {
        entry.insert(key.clone(), value.clone());
    }
    if !entry.contains_key("children") {
        entry.insert("children", Json::Array(vec![]));
    }
    entry.into()
}

/// shlex.split in POSIX mode, for the options of one row: spaces separate, quotes group, a backslash escapes.
pub fn shell_split(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' && matches!(characters.peek(), Some('"' | '\\')) {
                current.push(characters.next().unwrap_or_default());
            } else {
                current.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            in_word = true;
        } else if c == '\\' {
            if let Some(next) = characters.next() {
                current.push(next);
            }
            in_word = true;
        } else if matches!(c, ' ' | '\t' | '\n' | '\r') {
            if in_word {
                words.push(std::mem::take(&mut current));
                in_word = false;
            }
        } else {
            current.push(c);
            in_word = true;
        }
    }
    if in_word {
        words.push(current);
    }
    words
}

/// The panel's entries from menu rows: labels, nesting, options and actions.
pub fn panel_entries(lines: &[String]) -> Vec<Json> {
    struct Node {
        entry: Object,
        children: Vec<usize>,
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    let mut parents: HashMap<usize, usize> = HashMap::new();
    static SPACES: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"\s{2,}").expect("pattern"));
    let spaces = &*SPACES;
    for raw in lines.iter().filter(|line| !line.is_empty()) {
        let mut level = 0;
        let entry = if raw.chars().all(|c| c == '-') {
            level = (raw.chars().count().saturating_sub(3)) / 2;
            object! { "label" => "", "separator" => true }
        } else {
            let mut line = raw.as_str();
            while let Some(rest) = line.strip_prefix("--") {
                level += 1;
                line = rest;
            }
            let (label, options) = match line.split_once(" | ") {
                Some((label, options)) => (label, options),
                None => (line, ""),
            };
            let mut attrs: HashMap<String, String> = HashMap::new();
            for part in shell_split(options) {
                if let Some((key, value)) = part.split_once('=') {
                    attrs.insert(key.to_string(), value.to_string());
                }
            }
            let attr = |key: &str| attrs.get(key).filter(|value| !value.is_empty()).cloned();
            let mut entry = object! { "label" => label.trim() };
            if let Some(image) = attr("templateimage").or_else(|| attr("image")) {
                entry.insert("image", image);
                entry.insert("template", attr("templateimage").is_some());
            } else if let Some(symbol) = attr("sfimage") {
                entry.insert("symbol", symbol);
            }
            if attrs.get("panelsection").map(String::as_str) == Some("true") {
                entry.insert("section", true);
            }
            if attrs.get("panelattention").map(String::as_str) == Some("true") {
                entry.insert("attention", true);
            }
            if let Some(level) =
                attrs.get("panelusagelevel").filter(|l| ["normal", "warning", "critical"].contains(&l.as_str()))
            {
                entry.insert("usageLevel", level.as_str());
            }
            if let Some(share) = attrs.get("panelshare").and_then(|share| share.parse::<f64>().ok()) {
                entry.insert("share", (share / 100.0).clamp(0.0, 1.0));
            }
            if let Some(level) =
                attrs.get("panelsharelevel").filter(|l| ["normal", "warning", "critical"].contains(&l.as_str()))
            {
                entry.insert("shareLevel", level.as_str());
            }
            if let Some(light) =
                attrs.get("panelstatus").filter(|l| ["new", "ok", "issue", "unknown"].contains(&l.as_str()))
            {
                entry.insert("statusLight", light.as_str());
            }
            if let Some(radio) = attrs.get("panelradio").filter(|r| *r == "on" || *r == "off") {
                entry.insert("radio", true);
                entry.insert("checked", radio == "on");
            }
            if let Some(badge) = attr("badge") {
                entry.insert("value", badge);
            }
            if let Some(fallback) = attr("panelfallback") {
                entry.insert("fallbacks", Json::Array(fallback.split(FALLBACK_SEPARATOR).map(Json::from).collect()));
            }
            if let Some(gauges) = attr("panelgauges") {
                let bars: Vec<Json> = gauges
                    .split(FALLBACK_SEPARATOR)
                    .filter_map(|bar| {
                        let mut fields = bar.split(GAUGE_FIELD);
                        let (name, used, level) = (fields.next()?, fields.next()?.parse::<f64>().ok()?, fields.next()?);
                        let place = fields.next()?.parse::<i64>().ok()?;
                        let mut bar = object! { "label" => name, "used" => used, "level" => level, "place" => place };
                        if let Some(group) = fields.next().filter(|group| !group.is_empty()) {
                            bar.insert("group", group);
                        }
                        let marks: Vec<Json> = fields
                            .next()
                            .unwrap_or("")
                            .split(',')
                            .filter_map(|mark| mark.rsplit_once(':'))
                            .map(|(image, template)| object! { "image" => image, "template" => template == "1" }.into())
                            .collect();
                        if !marks.is_empty() {
                            bar.insert("marks", Json::Array(marks));
                        }
                        Some(bar.into())
                    })
                    .collect();
                if !bars.is_empty() {
                    entry.insert("gauges", Json::Array(bars));
                }
            }
            if let Some(detail) = attr("paneldetail") {
                entry.insert("detail", detail);
            }
            if let Some(key) = attr("panelkey") {
                entry.insert("key", key);
            }
            if let Some(effort) = attr("paneleffort") {
                entry.insert("effort", effort);
            }
            if let Some(tool) = attr("paneltool") {
                entry.insert("tool", tool);
            }
            if let Some(href) = attr("href") {
                entry.insert("href", href);
            }
            if attrs.get("param2").map(String::as_str) == Some("--action") && attr("param3").is_some() {
                let parts: Vec<Json> = (3..20)
                    .filter_map(|index| attrs.get(&format!("param{index}")))
                    .map(|v| Json::from(v.as_str()))
                    .collect();
                entry.insert("action", Json::Array(parts));
            }
            if level > 0
                && label.chars().next().is_some_and(|first| "●○?".contains(first))
                && let Some(tooltip) = attr("tooltip")
            {
                // The panel draws the status light; the text mark is only for SwiftBar's own menu.
                let rest: String = label.chars().skip(1).collect();
                let text = spaces.replace_all(rest.trim(), " · ").into_owned();
                entry.insert("label", text.split(" · ").next().unwrap_or(&text).to_string());
                entry.insert("detail", tooltip);
            }
            entry
        };
        let index = nodes.len();
        nodes.push(Node { entry, children: Vec::new() });
        match parents.get(&(level.wrapping_sub(1))).copied().filter(|_| level > 0) {
            Some(parent) => nodes[parent].children.push(index),
            None => roots.push(index),
        }
        parents.insert(level, index);
        parents.retain(|key, _| *key <= level);
    }
    fn build(nodes: &[Node], index: usize) -> Json {
        let node = &nodes[index];
        let children: Vec<Json> = node.children.iter().map(|child| build(nodes, *child)).collect();
        // "children" sits where Python's dict put it: after label (and separator).
        let mut ordered = Object::new();
        ordered.insert("label", node.entry.get("label").cloned().unwrap_or(Json::Null));
        if let Some(separator) = node.entry.get("separator") {
            ordered.insert("separator", separator.clone());
        }
        ordered.insert("children", Json::Array(children));
        for (key, value) in node.entry.iter() {
            if !ordered.contains_key(key) {
                ordered.insert(key.clone(), value.clone());
            }
        }
        ordered.into()
    }
    roots.iter().map(|root| build(&nodes, *root)).collect()
}

/// format(n, ','): thousands separated by commas.
pub fn grouped(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0 { format!("-{out}") } else { out }
}

fn without_new_bridge(entries: &[Json]) -> Vec<Json> {
    entries
        .iter()
        .filter(|entry| entry.get("action") != Some(&action(&["set-claude-local", "true"])))
        .map(|entry| {
            let mut fields = entry.as_object().cloned().unwrap_or_default();
            let children = fields.get("children").and_then(Json::as_array).cloned().unwrap_or_default();
            fields.insert("children", Json::Array(without_new_bridge(&children)));
            fields.into()
        })
        .collect()
}

impl Runtime {
    pub fn resource_panel_entries(&self, data: &Object) -> Vec<Json> {
        let entries = panel_entries(&self.management_lines(data));
        let services: HashMap<String, &catalog::Service> =
            catalog::SERVICES.iter().map(|service| (service.label(), service)).collect();
        let loaders: Vec<String> = self.external_loaders().into_iter().map(|(name, _)| name).collect();
        let mut groups: IndexMap<&str, Vec<Json>> = IndexMap::new();
        for name in ["订阅", "API", "其他"] {
            groups.insert(name, Vec::new());
        }
        for entry in entries {
            let Some(mut fields) = entry.as_object().cloned() else { continue };
            if fields.contains_key("separator") {
                continue;
            }
            let label = py::str(fields.get("label"));
            let service = services.get(&label).copied();
            let source = service.map(|service| service.key.to_string()).or_else(|| {
                if label.starts_with("Komari 监控") {
                    Some("komari".into())
                } else if label == "工具更新" {
                    Some("updates".into())
                } else if label == "会话" {
                    Some("sessions".into())
                } else if label.starts_with("OpenCodex 管理") {
                    Some("opencodex".into())
                } else {
                    None
                }
            });
            if fields.get("children").and_then(Json::as_array).is_some_and(|children| !children.is_empty())
                && let Some(source) = &source
                && !self.resource_cache_names(source, &loaders).is_empty()
            {
                fields.insert("onOpenAction", action(&["refresh-source", source]));
            }
            // Refresh sits beside Summary; SwiftBar's own submenu covers its housekeeping.
            if label == "刷新数据" {
                continue;
            }
            // The module a row is, so the panel can drag it to another place in its group.
            if let Some(source) = &source {
                fields.insert("module", source.as_str());
            }
            let group = service.map_or("其他", |service| service.category);
            groups.entry(group).or_default().push(fields.into());
        }
        // Each group in the order the user dragged its rows into (a row that is no module, Starmeter's, stays last).
        let order = preferences::home_order(&self.settings());
        for items in groups.values_mut() {
            items.sort_by_key(|entry| {
                entry
                    .get("module")
                    .and_then(Json::as_str)
                    .and_then(|key| order.iter().position(|known| *known == key))
                    .unwrap_or(usize::MAX)
            });
        }
        // Groups are separated by a line; their names are obvious from the rows themselves.
        let mut result: Vec<Json> = Vec::new();
        for (_, items) in groups {
            if items.is_empty() {
                continue;
            }
            if !result.is_empty() {
                result.push(separator());
            }
            result.extend(items);
        }
        result
    }

    pub fn resource_cache_names(&self, source: &str, loaders: &[String]) -> Vec<String> {
        let has = |name: &str| loaders.iter().any(|loader| loader == name);
        if source == "opencodex" {
            return if has("opencodex") {
                ENDPOINTS.iter().map(|(name, _, _)| name.to_string()).collect()
            } else {
                vec![]
            };
        }
        if source == "chatgpt" && self.chatgpt_source() == "proxy" {
            return if has("opencodex") {
                ["healthz", "quota", "accounts", "active"].iter().map(|name| name.to_string()).collect()
            } else {
                vec![]
            };
        }
        if source == "updates" {
            return ["app_updates", "badge"].iter().filter(|name| has(name)).map(|name| name.to_string()).collect();
        }
        let Some(name) = RESOURCE_CACHES.iter().find(|pair| pair.0 == source).map(|pair| pair.1) else { return vec![] };
        loaders
            .iter()
            .filter(|loader| {
                *loader == name || loader.starts_with(&format!("{source}@")) || loader.starts_with(&format!("{name}@"))
            })
            .cloned()
            .collect()
    }

    // Module options and their connection pages

    pub fn source_locations(&self, key: &str) -> Vec<String> {
        let root = self.source_path(key);
        let is_dir = |path: &str| Path::new(path).is_dir();
        if key == "claude" {
            let mut roots = vec![root];
            roots.extend(claude_app::project_roots(&self.home, &self.environment));
            return roots;
        }
        if key == "workbuddy" {
            let roots: Vec<String> = [".workbuddy-ai", ".workbuddy"]
                .iter()
                .map(|folder| format!("{root}/{folder}/projects"))
                .filter(|path| is_dir(path))
                .collect();
            if !roots.is_empty() {
                return roots;
            }
            if root == self.home {
                return vec![format!("{}/.workbuddy-ai/projects", self.home)];
            }
            if is_dir(&format!("{root}/projects")) {
                return vec![format!("{root}/projects")];
            }
        }
        if key == "codex" {
            let roots: Vec<String> = ["sessions", "archived_sessions"]
                .iter()
                .map(|folder| format!("{root}/{folder}"))
                .filter(|p| is_dir(p))
                .collect();
            if !roots.is_empty() {
                return roots;
            }
        }
        // Gemini CLI's sessions and the folders Antigravity's app, agy CLI and IDE keep their conversations in.
        if key == "gemini" {
            let folders: Vec<String> =
                ["tmp", "antigravity/conversations", "antigravity-cli/conversations", "antigravity-ide/conversations"]
                    .iter()
                    .map(|folder| format!("{root}/{folder}"))
                    .filter(|folder| is_dir(folder))
                    .collect();
            if !folders.is_empty() {
                return folders;
            }
        }
        if key == "qoder" && is_dir(&format!("{root}/projects")) {
            return vec![format!("{root}/projects")];
        }
        if root.is_empty() { vec![] } else { vec![runtime::absolute(&root)] }
    }

    fn client_connection_entry(&self, key: &str) -> Json {
        let proxy = key == "opencodex";
        let configured = if proxy { self.opencodex_configured() } else { self.connection_ready("chatgpt") };
        let root = if proxy { self.ocx_home.clone() } else { self.codex_home_absolute() };
        let mut children: Vec<Json> = Vec::new();
        if !proxy {
            let source = if self.chatgpt_source() == "proxy" { "OpenCodex 账户" } else { "本机 ChatGPT 登录" };
            children.push(leaf(&format!("当前来源 · {source}")));
            children.push(leaf("勾选 OpenCodex 后改用 OpenCodex 账户"));
            if self.chatgpt_source() == "proxy" {
                children.push(location_entry("账户管理地址", std::slice::from_ref(&self.base)));
            }
            children.push(separator());
        }
        children.push(location_entry(if proxy { "配置目录" } else { "本机登录目录" }, std::slice::from_ref(&root)));
        if proxy {
            children.push(location_entry("管理地址", std::slice::from_ref(&self.base)));
            children.push(location_entry("管理令牌文件", std::slice::from_ref(&self.token_file)));
        }
        children.push(with(
            "选择配置目录…",
            object! { "symbol" => "folder", "action" => action(&["choose-client-home", key]) },
        ));
        if proxy {
            children.push(with("修改管理地址…", object! { "action" => action(&["set-proxy-address"]) }));
            children.push(with("选择管理令牌文件…", object! { "action" => action(&["choose-admin-token"]) }));
        }
        children.push(with("恢复自动读取", object! { "action" => action(&["reset-client-connection", key]) }));
        if !proxy {
            let state = Path::new(&self.state_dir);
            let using_proxy = self.chatgpt_source() == "proxy";
            if using_proxy {
                let cached_accounts = crate::multi_account::opencodex_cached_accounts(self);
                if cached_accounts.is_empty() {
                    children.push(with(
                        "账号别名…",
                        object! { "symbol" => "tag", "action" => action(&["set-account-alias", "chatgpt"]) },
                    ));
                } else {
                    for (idx, raw) in cached_accounts.iter().enumerate() {
                        let Some(fields) = raw.as_object() else { continue };
                        let raw_id = fields.get("id").and_then(Json::as_str).unwrap_or("");
                        let fp = crate::multi_account::opencodex_account_fingerprint(self, raw_id, idx);
                        let alias = crate::multi_account::alias(state, "chatgpt", &fp).or_else(|| {
                            let legacy =
                                crate::multi_account::opencodex_legacy_fingerprint(raw_id, idx, &self.device_id());
                            crate::multi_account::alias(state, "chatgpt", &legacy)
                        });
                        let fallback_name = fields
                            .get("logLabel")
                            .and_then(Json::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .map(String::from)
                            .unwrap_or_else(|| format!("账号 {}", idx + 1));
                        let row_label = if cached_accounts.len() == 1 {
                            "账号别名…".to_string()
                        } else {
                            format!("{fallback_name} · 别名…")
                        };
                        let mut alias_fields = object! {
                            "symbol" => "tag",
                            "action" => action(&["set-account-alias", "chatgpt", &fp]),
                        };
                        if let Some(a) = alias {
                            alias_fields.insert("value", a);
                        }
                        children.push(with(&row_label, alias_fields));
                    }
                }
                let saved_dirs = crate::multi_account::directories(state, "chatgpt");
                if !saved_dirs.is_empty() {
                    children.push(leaf("已保存的本机账号目录仅在关闭 OpenCodex 时生效"));
                    for dir in saved_dirs {
                        children.push(with(
                            &dir.label,
                            object! {
                                "detail" => format!("未启用（OpenCodex 接管中） · {}", dir.path),
                                "verbatim" => true,
                                "children" => Json::Array(vec![
                                    with("重命名…", object! { "action" => action(&["rename-account-dir", "chatgpt", &dir.id]) }),
                                    with("删除…", object! { "action" => action(&["remove-account-dir", "chatgpt", &dir.id]) }),
                                ]),
                            },
                        ));
                    }
                }
            } else {
                let (fp, _) = crate::multi_account::subscription_fingerprint(self, "chatgpt", None);
                let alias = crate::multi_account::alias(state, "chatgpt", &fp);
                let mut alias_fields = object! {
                    "symbol" => "tag",
                    "action" => action(&["set-account-alias", "chatgpt"]),
                };
                if let Some(a) = alias {
                    alias_fields.insert("value", a);
                }
                children.push(with("账号别名…", alias_fields));
                for dir in crate::multi_account::directories(state, "chatgpt") {
                    children.push(with(
                        &dir.label,
                        object! {
                            "detail" => dir.path.as_str(),
                            "verbatim" => true,
                            "children" => Json::Array(vec![
                                with("重命名…", object! { "action" => action(&["rename-account-dir", "chatgpt", &dir.id]) }),
                                with("删除…", object! { "action" => action(&["remove-account-dir", "chatgpt", &dir.id]) }),
                            ]),
                        },
                    ));
                }
                children.push(with(
                    "添加账号目录…",
                    object! { "symbol" => "plus", "action" => action(&["add-account-dir", "chatgpt"]) },
                ));
            }
        }
        if Path::new(&root).is_dir() {
            children.push(with(
                REVEAL_LABEL,
                object! { "symbol" => "folder", "action" => action(&["reveal-client-home", key]) },
            ));
        }
        object! {
            "label" => if proxy { "OpenCodex" } else { "ChatGPT 订阅" }, "value" => if configured { "已配置" } else { "未配置" },
            "symbol" => if proxy { "network" } else { "person.crop.circle" }, "children" => Json::Array(children),
        }
        .into()
    }

    fn cursor_connection_entry(&self) -> Json {
        let enabled = self.settings().get("cursorUsage").is_some_and(Json::is_truthy);
        // Cursor became Grok Build on 2026-11-30: said first while people still know it by the old name.
        let mut children = vec![
            leaf("原名 Cursor，2026 年 11 月 30 日改名"),
            with(
                "读取 Grok Build 用量记录",
                object! {
                    "detail" => "用本机 Grok Build 登录查询 cursor.com，令牌只在内存中使用", "checked" => enabled,
                    "action" => action(&["set-cursor-usage", if enabled { "false" } else { "true" }]),
                },
            ),
            leaf("来源 · Grok Build 桌面版与 Cursor CLI"),
            leaf("两者同一账户，用量都在账户记录里"),
            location_entry(
                "登录来源",
                &[
                    format!("{}/state.vscdb", self.source_path("cursor")),
                    cursor::cli_auth(&self.home, &self.environment),
                ],
            ),
        ];
        // The keychain switch the Cursor page has, here too: the message that sends the user to it is seen on the tool's
        // page and in the module grid as well.
        let keychain = self.settings().get("cursorKeychain").is_some_and(Json::is_truthy);
        if enabled && cfg!(target_os = "macos") && (keychain || cursor::login_encrypted(&self.home, &self.environment))
        {
            children.insert(
                2,
                with(
                    "从钥匙串读取登录",
                    object! {
                        "detail" => if keychain {
                            "用钥匙串里的“Cursor Safe Storage”解开 Grok Build 的登录，令牌只在内存中使用"
                        } else {
                            "这个版本的 Grok Build 把登录加密存进了钥匙串；打开后 macOS 会询问是否允许，选“始终允许”"
                        },
                        "symbol" => "lock", "checked" => keychain,
                        "action" => action(&["set-cursor-keychain", if keychain { "false" } else { "true" }]),
                    },
                ),
            );
        }
        if let Some(app) = self.update_app_path("cursor") {
            children.push(with("打开 Grok Build", object! { "symbol" => "macwindow", "href" => self.file_href(&app) }));
        }
        object! {
            "label" => "Grok Build", "value" => if enabled { "已配置" } else { "未配置" }, "symbol" => "key",
            "children" => Json::Array(children),
        }
        .into()
    }

    fn service_connection_entry(&self, key: &str, data: &Object) -> Json {
        /// The rows less any 立即刷新, at every depth (a key's rows sit under it).
        fn without_refresh(rows: Vec<Json>) -> Vec<Json> {
            rows.into_iter()
                .filter(|row| {
                    row.get("action").and_then(Json::as_array).and_then(|action| action.first())
                        != Some(&Json::from("refresh-now"))
                })
                .map(|row| match row {
                    Json::Object(mut entry) => {
                        if let Some(children) = entry.get("children").and_then(Json::as_array).cloned() {
                            entry.insert("children", Json::Array(without_refresh(children)));
                        }
                        Json::Object(entry)
                    }
                    other => other,
                })
                .collect()
        }
        let service = catalog::by_key(key);
        let configured = self.connection_ready(key);
        let value = if configured { "已配置" } else { "未配置" };
        let note = catalog::SETUP_NOTES.iter().find(|pair| pair.0 == key).map(|pair| pair.1);
        if let Some(service) = service.filter(|service| service.category == "API") {
            // The same key list as the homepage, plus pointing the classic connection at a key file.
            let mut children = panel_entries(&self.api_lines(key, data))
                .first()
                .and_then(|entry| entry.get("children"))
                .and_then(Json::as_array)
                .cloned()
                .unwrap_or_default();
            // Off the homepage nothing reads it in the background, so 立即刷新 would have nothing to do here.
            if !self.module_enabled(key) {
                children = without_refresh(children);
            }
            let at = children.len().saturating_sub(1);
            children.insert(at, with("选择密钥文件…", object! { "action" => action(&["configure-connection", key]) }));
            if !configured && let Some(note) = note {
                children.insert(0, leaf(note));
            }
            return object! { "label" => service.label(), "value" => value, "symbol" => "key", "children" => Json::Array(children) }
                .into();
        }
        let settings = self.settings();
        if key == "claude-subscription"
            && let Some(service) = service
        {
            let oauth = settings.get("claudeOAuthUsage").is_some_and(Json::is_truthy);
            let local = claude_subscription::local_enabled(&self.state_dir);
            let oauth_row = with(
                "Claude Code 登录查询",
                object! { "checked" => oauth, "action" => action(&["set-claude-oauth", if oauth { "false" } else { "true" }]) },
            );
            let app_snapshot =
                location_entry("App 快照文件", &[format!("{}/plan-usage-history.json", self.source_path("claude"))]);
            let mut children = if cfg!(windows) {
                let state = Path::new(&self.state_dir);
                let (fp, _) = crate::multi_account::subscription_fingerprint(self, "claude-subscription", None);
                let mut alias_fields = object! {
                    "symbol" => "tag",
                    "action" => action(&["set-account-alias", "claude-subscription"]),
                };
                if let Some(a) = crate::multi_account::alias(state, "claude-subscription", &fp) {
                    alias_fields.insert("value", a);
                }
                let mut rows = vec![
                    oauth_row,
                    location_entry("Code 登录目录", &[self.claude_config_root()]),
                    app_snapshot,
                    with("选择 Claude 数据目录…", object! { "action" => action(&["choose-source", "claude"]) }),
                    with("账号别名…", alias_fields),
                ];
                for dir in crate::multi_account::directories(state, "claude-subscription") {
                    rows.push(with(
                        &dir.label,
                        object! {
                            "detail" => dir.path.as_str(),
                            "verbatim" => true,
                            "children" => Json::Array(vec![
                                with("重命名…", object! { "action" => action(&["rename-account-dir", "claude-subscription", &dir.id]) }),
                                with("删除…", object! { "action" => action(&["remove-account-dir", "claude-subscription", &dir.id]) }),
                            ]),
                        },
                    ));
                }
                rows.push(with(
                    "添加账号目录…",
                    object! { "symbol" => "plus", "action" => action(&["add-account-dir", "claude-subscription"]) },
                ));
                rows.push(with("打开订阅用量", object! { "href" => service.url }));
                rows
            } else {
                let mut children = vec![
                    oauth_row,
                    location_entry("Code 登录来源", &[self.claude_config_root()]),
                    with(
                        if local { "关闭本机回传" } else { "启用本机用量回传…" },
                        object! { "action" => action(&["set-claude-local", if local { "false" } else { "true" }]) },
                    ),
                    if local {
                        location_entry("本机快照", &[format!("{}/{SNAPSHOT_FILE}", self.state_dir)])
                    } else {
                        app_snapshot
                    },
                ];
                if settings.get("claudeLiveUsage").is_some_and(Json::is_truthy) {
                    children
                        .push(with("清除在线查询授权", object! { "action" => action(&["set-claude-live", "false"]) }));
                }
                children
                    .push(with("选择 Claude 数据目录…", object! { "action" => action(&["choose-source", "claude"]) }));
                let state = Path::new(&self.state_dir);
                let (fp, _) = crate::multi_account::subscription_fingerprint(self, "claude-subscription", None);
                let mut alias_fields = object! {
                    "symbol" => "tag",
                    "action" => action(&["set-account-alias", "claude-subscription"]),
                };
                if let Some(a) = crate::multi_account::alias(state, "claude-subscription", &fp) {
                    alias_fields.insert("value", a);
                }
                children.push(with("账号别名…", alias_fields));
                for dir in crate::multi_account::directories(state, "claude-subscription") {
                    children.push(with(
                        &dir.label,
                        object! {
                            "detail" => dir.path.as_str(),
                            "verbatim" => true,
                            "children" => Json::Array(vec![
                                with("重命名…", object! { "action" => action(&["rename-account-dir", "claude-subscription", &dir.id]) }),
                                with("删除…", object! { "action" => action(&["remove-account-dir", "claude-subscription", &dir.id]) }),
                            ]),
                        },
                    ));
                }
                children.push(with(
                    "添加账号目录…",
                    object! { "symbol" => "plus", "action" => action(&["add-account-dir", "claude-subscription"]) },
                ));
                children.push(with("打开 Claude", object! { "action" => action(&["open-claude"]) }));
                children.push(with("打开订阅用量", object! { "href" => service.url }));
                children
            };
            // Claude Code's sign-in went back and forth with the App's account: say why figures can go astray, and how
            // to keep the two apart.
            if !claude_subscription::own_config_dir(&self.environment)
                && let Some(app_fp) = claude_subscription::desktop(&self.source_path("claude"), crate::runtime::now())
                    .get("accountFp")
                    .and_then(Json::as_str)
                && claude_subscription::code_login_goes_back_and_forth(&self.state_dir, app_fp, crate::runtime::now())
            {
                children.insert(
                    0,
                    with(
                        "Claude Code 的登录账号在来回变",
                        object! {
                            "symbol" => "exclamationmark",
                            "children" => Json::Array(vec![
                                leaf("近几天它在两个账号之间来回切换"),
                                leaf("Claude App 的 Code 标签和终端共用这份登录"),
                                leaf("用量可能记到另一个账号下"),
                                leaf("给终端的 Claude Code 单独设 CLAUDE_CONFIG_DIR"),
                                leaf("再用「添加账号目录…」把那个文件夹加进来"),
                                with("查看设置方法", object! { "href" => "https://code.claude.com/docs/en/authentication" }),
                            ]),
                        },
                    ),
                );
            }
            return object! {
                "label" => service.label(), "value" => value, "symbol" => "person.crop.circle", "children" => Json::Array(children),
            }
            .into();
        }
        let url = service.map_or("", |service| service.url);
        let mut children: Vec<Json>;
        if catalog::manual_subscriptions().contains(&key) {
            children = vec![leaf("手动标记，未验证套餐")];
            if configured {
                children.push(location_entry("本机标记文件", &[format!("{}/preferences.json", self.state_dir)]));
            }
            children.push(with(
                if configured { "清除配置标记" } else { "标记为已配置" },
                object! { "action" => action(&["set-subscription", key, if configured { "false" } else { "true" }]) },
            ));
            children.push(with("打开订阅管理", object! { "symbol" => "arrow.up.right", "href" => url }));
        } else if key == "minimax" {
            let file = self.environment.get("MINIMAX_API_KEY_FILE").cloned().unwrap_or_default();
            children = if configured && !file.is_empty() {
                vec![location_entry("密钥文件", &[runtime::absolute(&paths::expand_user(&file).to_string_lossy())])]
            } else {
                vec![]
            };
            if !configured && let Some(note) = note {
                children.push(leaf(note));
            }
            children.push(with("选择密钥文件…", object! { "action" => action(&["configure-connection", key]) }));
            for entry in self.named_keys("minimax") {
                let id = py::str(entry.get("id"));
                let label = py::str(entry.get("label"));
                children.push(with(
                    &label,
                    object! {
                        "children" => Json::Array(vec![
                            with("重命名…", object! { "action" => action(&["rename-api-key", "minimax", &id]) }),
                            with("删除…", object! { "action" => action(&["remove-api-key", "minimax", &id]) }),
                        ]),
                    },
                ));
            }
            children.push(with(
                "添加 Key…",
                object! { "symbol" => "plus", "action" => action(&["add-api-key", "minimax"]) },
            ));
            if configured {
                children.push(with("清除连接设置…", object! { "action" => action(&["clear-connection", key]) }));
            }
            children.push(with("打开用量与账单", object! { "symbol" => "arrow.up.right", "href" => url }));
        } else if key == "gemini-subscription" {
            // Asked of Antigravity's app on this computer, nothing to set up: where it comes from and when it updates.
            let state = Path::new(&self.state_dir);
            let (fp, _) = crate::multi_account::subscription_fingerprint(self, "gemini-subscription", None);
            let mut alias_fields = object! {
                "symbol" => "tag",
                "action" => action(&["set-account-alias", "gemini-subscription"]),
            };
            if let Some(a) = crate::multi_account::alias(state, "gemini-subscription", &fp) {
                alias_fields.insert("value", a);
            }
            children = vec![
                leaf("来源 · Antigravity 本机额度"),
                leaf("Antigravity 开着时每分钟更新；关着时保留最近一次读到的额度"),
                with("账号别名…", alias_fields),
            ];
            if let Some(app) = crate::module_rows::antigravity_app(&self.home) {
                children.push(with(
                    "打开 Antigravity",
                    object! { "symbol" => "macwindow", "href" => self.file_href(&app) },
                ));
            }
            children.push(with("打开订阅管理", object! { "symbol" => "arrow.up.right", "href" => url }));
        } else if key == "qoder-subscription" {
            // Read from the Qoder CN app's own log, nothing to set up: where it reads, and how to bring it up to date.
            let roots = qoder::log_roots(&self.home, &self.environment);
            let found: Vec<String> = roots.iter().filter(|root| Path::new(root).is_dir()).cloned().collect();
            let state = Path::new(&self.state_dir);
            let (fp, _) = crate::multi_account::subscription_fingerprint(self, "qoder-subscription", None);
            let mut alias_fields = object! {
                "symbol" => "tag",
                "action" => action(&["set-account-alias", "qoder-subscription"]),
            };
            if let Some(a) = crate::multi_account::alias(state, "qoder-subscription", &fp) {
                alias_fields.insert("value", a);
            }
            children = vec![
                leaf("来源 · Qoder 桌面 App 的本机日志"),
                leaf("在 Qoder 窗口右下角打开 Credits 用量后更新"),
                location_entry("日志目录", if found.is_empty() { &roots[..1] } else { &found }),
                with("账号别名…", alias_fields),
            ];
            if let Some(app) = self.update_app_path("qoder") {
                children.push(with("打开 Qoder", object! { "symbol" => "macwindow", "href" => self.file_href(&app) }));
            }
            children.push(with("打开订阅用量", object! { "symbol" => "arrow.up.right", "href" => url }));
        } else {
            children =
                if configured { vec![location_entry("面板地址", &[self.komari_base_url()])] } else { vec![] };
            children.push(with("设置面板地址…", object! { "action" => action(&["configure-connection", key]) }));
            if configured {
                children.push(with("清除连接设置…", object! { "action" => action(&["clear-connection", key]) }));
            }
        }
        let symbol = if key == "komari" {
            "server.rack"
        } else if service.is_some_and(|service| service.category == "订阅") {
            "person.crop.circle"
        } else {
            "key"
        };
        let label = service.map(|service| service.label()).unwrap_or_else(|| "Komari 监控".into());
        object! { "label" => label, "value" => value, "symbol" => symbol, "children" => Json::Array(children) }.into()
    }

    /// Claude Code's configuration folder: the first of CLAUDE_CONFIG_DIR, else ~/.claude.
    pub fn claude_config_root(&self) -> String {
        let raw = self.environment.get("CLAUDE_CONFIG_DIR").map(|value| value.trim()).unwrap_or("");
        if raw.is_empty() {
            return format!("{}/.claude", paths::home().to_string_lossy());
        }
        let first = paths::expand_user(raw.split(',').next().unwrap_or(""));
        paths::resolve(&first)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| runtime::absolute(&first.to_string_lossy()))
    }

    /// The cache of what detection last found here, for these folders: the modules' pages say from it whether each
    /// tool was found, for five minutes, or until 重新查找 or 开始检测 looks again.
    pub fn detection_cache_name(&self) -> String {
        let pairs: Vec<Json> = preferences::USAGE
            .iter()
            .map(|key| Json::Array(vec![Json::from(*key), Json::from(self.source_path(key))]))
            .collect();
        format!("configured-sources-{}", &py::sha256_hex(py::dumps(&Json::Array(pairs)).as_bytes())[..12])
    }

    fn module_connections(&self, data: &Object) -> HashMap<String, Json> {
        let (detected, _) = self.cached_fetch(&self.detection_cache_name(), 300.0, 60.0, || {
            let modules: Vec<Json> = self.detected_modules().into_iter().map(Json::from).collect();
            Ok((Some(object! { "modules" => Json::Array(modules) }), None))
        });
        let found: HashSet<String> = detected
            .and_then(|detected| detected.get("modules").and_then(Json::as_array).cloned())
            .into_iter()
            .flatten()
            .filter_map(|key| key.as_str().map(String::from))
            .collect();
        let mut connections: HashMap<String, Json> = HashMap::new();
        let settings = self.settings();
        let custom_paths = settings.get("paths").and_then(Json::as_object).cloned().unwrap_or_default();
        let checks = self.read_cache("source-checks");
        let now = runtime::now();
        for module in preferences::MODULES.iter() {
            let key = module.key;
            if key == "cursor" {
                connections.insert(key.into(), self.cursor_connection_entry());
                continue;
            }
            if !preferences::USAGE.contains(&key) || key == "opencodex" {
                continue;
            }
            let custom =
                custom_paths.get(if key == "claude" { "claude-app" } else { key }).is_some_and(Json::is_truthy);
            let mut configured = found.contains(key) || (custom && Path::new(&self.source_path(key)).exists());
            if key == "deepseek-harness" {
                configured = Path::new(&self.source_path(key)).is_dir();
            }
            let origin = if configured {
                if custom { "来源 · 自定记录目录" } else { "来源 · 自动读取本机客户端" }
            } else {
                "未发现客户端或用量记录"
            };
            // 重新查找 looks for this tool again at once and puts it on the homepage when found; going back to finding
            // it automatically only means something once a folder was chosen.
            let mut children = vec![
                leaf(origin),
                look_again(
                    key,
                    checks.get(key).filter(|check| {
                        check.get("checkedAt").and_then(Json::number).is_some_and(|at| now - at < LOOKED_FOR)
                    }),
                ),
                with("选择记录目录…", object! { "action" => action(&["choose-source", key]) }),
            ];
            if custom {
                children.push(with("恢复自动查找", object! { "action" => action(&["auto-source", key]) }));
            }
            if configured {
                let locations = self.source_locations(key);
                let exists = locations.iter().any(|path| Path::new(path).exists());
                if !locations.is_empty() {
                    children
                        .insert(1, location_entry(if exists { "读取目录" } else { "默认目录 · 尚未生成" }, &locations));
                }
                if exists {
                    children.insert(
                        2,
                        with(
                            REVEAL_LABEL,
                            object! { "symbol" => "folder", "action" => action(&["reveal-source", key]) },
                        ),
                    );
                }
            }
            if key == "magpie" {
                children[0] = leaf(if configured {
                    "来源 · Magpie 本机网关记录"
                } else {
                    "未发现 Magpie 或网关记录"
                });
                if configured {
                    children.insert(1, leaf("只读取 usage.jsonl"));
                }
                if let Some(app) = self.update_app_path(key) {
                    children
                        .push(with("打开 Magpie", object! { "symbol" => "macwindow", "href" => self.file_href(&app) }));
                }
            }
            if key == "codex" {
                children[0] = leaf("来源 · 编程客户端的本机记录");
                children.insert(1, leaf("仅编程会话，不含普通聊天"));
            }
            if key == "gemini" && !custom {
                children[0] = leaf(if configured {
                    "来源 · Gemini CLI 与 Antigravity"
                } else {
                    "未发现 Gemini CLI 或 Antigravity 的记录"
                });
                if configured {
                    children.insert(1, leaf("含 Antigravity 的 App、agy CLI 与 IDE"));
                }
            }
            if key == "claude" {
                children[0] = leaf("来源 · Claude 桌面 App 与 Claude Code");
                children.insert(1, leaf("含 VS Code、JetBrains 与终端里的会话"));
                for child in children.iter_mut() {
                    if child.get("action") == Some(&action(&["choose-source", "claude"]))
                        && let Some(fields) = child.as_object_mut()
                    {
                        fields.insert("label", "选择 Claude 数据目录…");
                    }
                }
                children.push(with(
                    "打开 Claude",
                    object! { "symbol" => "macwindow", "action" => action(&["open-claude"]) },
                ));
            }
            connections.insert(
                key.into(),
                object! {
                    "label" => module.label.as_str(), "value" => if configured { "已配置" } else { "未配置" }, "symbol" => "folder",
                    "children" => Json::Array(children),
                }
                .into(),
            );
        }
        for service in catalog::SERVICES.iter() {
            let entry = match service.key {
                "chatgpt" => self.client_connection_entry("chatgpt"),
                "cursor-subscription" => {
                    let mut entry = self.cursor_connection_entry().as_object().cloned().unwrap_or_default();
                    entry.insert("label", service.label());
                    let state = Path::new(&self.state_dir);
                    let (fp, _) = crate::multi_account::subscription_fingerprint(self, "cursor-subscription", None);
                    let mut alias_fields = object! {
                        "symbol" => "tag",
                        "action" => action(&["set-account-alias", "cursor-subscription"]),
                    };
                    if let Some(a) = crate::multi_account::alias(state, "cursor-subscription", &fp) {
                        alias_fields.insert("value", a);
                    }
                    let mut rows = entry.get("children").and_then(Json::as_array).cloned().unwrap_or_default();
                    rows.push(with("账号别名…", alias_fields));
                    entry.insert("children", Json::Array(rows));
                    entry.into()
                }
                key => self.service_connection_entry(key, data),
            };
            connections.insert(service.key.into(), entry);
        }
        connections.insert("opencodex".into(), self.client_connection_entry("opencodex"));
        connections.insert("komari".into(), self.service_connection_entry("komari", data));
        connections
    }

    pub fn module_options(&self, data: &Object) -> Vec<Json> {
        let settings = self.settings();
        let connections = self.module_connections(data);
        let option = |key: &str| settings.get(key).cloned().unwrap_or(Json::Null);
        let radio = |label: &str, checked: bool, parts: &[&str]| {
            with(label, object! { "checked" => checked, "radio" => true, "action" => action(parts) })
        };
        let mut appearance: Vec<Json> = [("system", "跟随系统"), ("light", "浅色"), ("dark", "深色")]
            .iter()
            .map(|(key, label)| radio(label, option("theme") == Json::from(*key), &["set-theme", key]))
            .collect();
        appearance.push(separator());
        for (key, label) in [("solid", "实色"), ("frosted", "磨砂"), ("glass", "玻璃")] {
            appearance.push(radio(label, option("appearance") == Json::from(key), &["set-appearance", key]));
        }
        appearance.push(separator());
        // How the cards show: folded to two lines, each opened where it is.
        let collapse = option("allowCollapse").is_truthy();
        appearance.push(with(
            "允许折叠",
            object! {
                "detail" => "卡片折成两行，点卡片就地展开", "symbol" => "rectangle.compress.vertical", "checked" => collapse,
                "action" => action(&["set-collapse", if collapse { "false" } else { "true" }]),
            },
        ));
        let level = option("usageAlert");
        let mut alert_rows: Vec<Json> = preferences::ALERT_LEVELS[1..]
            .iter()
            .chain(std::iter::once(&0))
            .map(|value| {
                let label = if *value != 0 { format!("{value}%") } else { "关闭".into() };
                radio(&label, level == Json::Int(*value), &["set-usage-alert", &value.to_string()])
            })
            .collect();
        let reminder = option("resetReminder").is_truthy();
        alert_rows.push(separator());
        alert_rows.push(with(
            "重置前提醒",
            object! {
                "detail" => "每周窗口用了不到 85%，重置前 12 小时提醒", "checked" => reminder,
                "action" => action(&["set-reset-reminder", if reminder { "false" } else { "true" }]),
            },
        ));
        let cny = option("currency") == Json::from("CNY");
        let rate = option("cnyRate");
        let menu_bar = option("menuBar").as_str().unwrap_or("none").to_string();
        let alert = option("usageAlert").number().unwrap_or(0.0);
        let service = option("serviceStatus").is_truthy();
        let keep = option("keepCleanedUsage").is_truthy();
        let section = |label: &str| with(label, object! { "section" => true });
        let rate_text = if rate.is_truthy() {
            format!("{:.4} · 手动", rate.number().unwrap_or(0.0))
        } else {
            "每天自动更新".into()
        };
        let selected = self.selected_range();
        let range_label = RANGES.iter().find(|(key, _)| *key == selected).map_or("", |(_, label)| *label);
        // The settings by what they are for, each a page of its own: how the panel looks, how it opens and is set up,
        // what it tells of, and the data it keeps and exports.
        appearance.push(with(
            "金额显示",
            object! {
                "symbol" => if cny { "yensign.circle" } else { "dollarsign.circle" }, "value" => if cny { "人民币" } else { "美元" },
                "children" => Json::Array(vec![
                    radio("美元（$）", option("currency") == Json::from("USD"), &["set-currency", "USD"]),
                    radio("人民币（¥）", cny, &["set-currency", "CNY"]),
                    separator(),
                    with("汇率…", object! {
                        "value" => rate_text, "detail" => "API 等值估算按这个汇率换成人民币；订阅月费与 API 实际花费仍是美元",
                        "action" => action(&["set-cny-rate"]),
                    }),
                ]),
            },
        ));
        let mut general = vec![
            with(
                "菜单栏显示",
                object! {
                    "symbol" => "menubar.rectangle",
                    "value" => MENU_BAR_LABELS.iter().find(|(key, _)| *key == menu_bar).map_or("", |(_, label)| *label),
                    "children" => Json::Array(MENU_BAR_LABELS.iter().map(|(key, label)| radio(label, menu_bar == *key, &["set-menu-bar", key])).collect()),
                },
            ),
            with(
                "自动更新 Starmeter",
                object! {
                    "symbol" => "arrow.triangle.2.circlepath",
                    "detail" => "有新版本时，趁面板关着自动下载、校验并装好；设置、Key 和统计记录都保留",
                    "checked" => option("autoUpdate").is_truthy(),
                    "action" => action(&["set-auto-update", if option("autoUpdate").is_truthy() { "false" } else { "true" }]),
                },
            ),
            section("模块与配置"),
            with(
                "自动检测",
                object! {
                    "symbol" => "sparkle.magnifyingglass",
                    "children" => Json::Array(vec![
                        leaf("把新找到的加到主页，已勾选的不变；不读取对话正文，不显示 Key"),
                        separator(),
                        with("开始检测…", object! { "symbol" => "sparkle.magnifyingglass", "action" => action(&["detect-modules"]) }),
                    ]),
                },
            ),
            self.home_order_row(),
            with("高级配置文件…", object! { "symbol" => "doc.text", "action" => action(&["open-settings"]) }),
            with("恢复默认模块", object! { "action" => action(&["reset-modules"]) }),
        ];
        if !self.updates_itself() {
            general.retain(|row| row.get("label") != Some(&Json::from("自动更新 Starmeter")));
        }
        let alerts = vec![
            with(
                "用量提醒",
                object! {
                    "detail" => "订阅窗口用到所选比例时通知一次", "symbol" => "bell",
                    "value" => if alert != 0.0 { format!("{}%", alert as i64) } else { "关闭".into() },
                    "children" => Json::Array(alert_rows),
                },
            ),
            with(
                "服务状态",
                object! {
                    "detail" => "每 5 分钟查一次 Claude、OpenAI、Grok Build 的官方状态页，出问题时标在卡片上", "symbol" => "waveform.path.ecg",
                    "checked" => service, "action" => action(&["set-service-status", if service { "false" } else { "true" }]),
                },
            ),
        ];
        let data_rows = vec![
            with(
                "保留已清理记录的用量",
                object! {
                    "detail" => "工具删掉旧记录后仍计入“全部”等统计", "symbol" => "archivebox", "checked" => keep,
                    "action" => action(&["set-keep-usage", if keep { "false" } else { "true" }]),
                },
            ),
            with(
                "导出用量",
                object! {
                    "symbol" => "square.and.arrow.up", "value" => range_label,
                    "children" => Json::Array(vec![
                        with("CSV（每天每个工具一行）…", object! { "action" => action(&["export-usage", "csv"]) }),
                        with("JSON…", object! { "action" => action(&["export-usage", "json"]) }),
                    ]),
                },
            ),
        ];
        // The settings first, a group of their own like the modules' below.
        let mut options = vec![
            section("设置"),
            with("外观", object! { "symbol" => "circle.lefthalf.filled", "children" => Json::Array(appearance) }),
            with("通用", object! { "symbol" => "slider.horizontal.3", "children" => Json::Array(general) }),
            with("提醒", object! { "symbol" => "bell", "children" => Json::Array(alerts) }),
            with("数据", object! { "symbol" => "externaldrive", "children" => Json::Array(data_rows) }),
            self.devices_row(),
        ];
        let mut group: Option<&str> = None;
        let visible = settings.get("visible").and_then(Json::as_array).cloned().unwrap_or_default();
        for module in preferences::MODULES.iter() {
            if Some(module.category) != group {
                let label = catalog::GROUP_LABELS
                    .iter()
                    .find(|pair| pair.0 == module.category)
                    .map_or(module.category, |pair| pair.1);
                options.push(section(label));
                group = Some(module.category);
            }
            let enabled = visible.contains(&Json::from(module.key));
            let connection = connections.get(module.key).and_then(Json::as_object).cloned().unwrap_or_default();
            let toggle = action(&["set-module", module.key, if enabled { "false" } else { "true" }]);
            // A module's page leads with the switch the grid's checkbox is: whether it shows on the homepage.
            let mut page = connection.get("children").and_then(Json::as_array).cloned().unwrap_or_default();
            if !page.is_empty() {
                page.splice(
                    0..0,
                    [with("在主页显示", object! { "checked" => enabled, "action" => toggle.clone() }), separator()],
                );
            }
            let mut row = object! {
                "label" => module.label.as_str(), "checked" => enabled, "action" => toggle, "children" => Json::Array(page),
            };
            for (field, value) in self.module_icon(module.key).iter() {
                row.insert(field.clone(), value.clone());
            }
            if let Some(value) = connection.get("value").filter(|value| value.is_truthy()) {
                row.insert("value", value.clone());
            }
            options.push(row.into());
        }
        options
    }

    pub fn range_options(&self, key: Option<&str>) -> Vec<Json> {
        let chosen = key.map(String::from).unwrap_or_else(|| self.selected_range());
        RANGES
            .iter()
            .map(|(key, label)| {
                object! {
                    "label" => *label, "action" => action(&["set-range", key]), "checked" => *key == chosen,
                    "children" => Json::Array(vec![]),
                }
                .into()
            })
            .collect()
    }

    /// Combining computers, shown on 网络访问 › 多设备 (not in the settings' grid): a synced folder, built-in WebDAV
    /// and self-hosted Starmeter Hub, this computer's name, and the other computers combined.
    pub fn devices_row(&self) -> Json {
        let detail = "支持同步文件夹、WebDAV（坚果云/Alist/NAS）或自建 Starmeter Hub 合并多台电脑用量，也可按单台查看；只同步工具、模型与用量数字";
        let folder_guide = "把各台电脑指向同一个 iCloud 云盘、Dropbox 或 OneDrive 目录，自动汇总用量";
        let webdav_guide = "内置 WebDAV 客户端，支持坚果云、Alist、Nextcloud、NAS 等，无需本地挂载";
        let hub_docs_url = "https://github.com/timecatbit/starmeter/tree/main/docker/hub";
        let folder_root = self.devices_root();
        let webdav_cfg = crate::webdav::load_config(Path::new(&self.state_dir));
        let hub_cfg = crate::hub_sync::load_config(Path::new(&self.state_dir));
        let unconfigured_folder_row = with(
            "同步文件夹",
            object! {
                "symbol" => "folder",
                "value" => "未连接",
                "children" => Json::Array(vec![
                    leaf(folder_guide),
                    separator(),
                    with("选择同步文件夹…", object! { "symbol" => "folder", "action" => action(&["choose-sync-folder"]) }),
                ]),
            },
        );
        let unconfigured_webdav_row = with(
            "WebDAV 同步",
            object! {
                "symbol" => "icloud",
                "value" => "未连接",
                "children" => Json::Array(vec![
                    leaf(webdav_guide),
                    separator(),
                    with("配置 WebDAV 同步…", object! { "symbol" => "icloud", "action" => action(&["configure-webdav"]) }),
                ]),
            },
        );
        let unconfigured_hub_row = with(
            "自建 Hub",
            object! {
                "symbol" => "server.rack",
                "value" => "未连接",
                "children" => Json::Array(vec![
                    with("连接自建 Hub…", object! { "symbol" => "server.rack", "action" => action(&["configure-hub"]) }),
                    with("查看部署说明", object! { "symbol" => "arrow.up.right", "href" => hub_docs_url }),
                ]),
            },
        );
        if folder_root.is_none() && webdav_cfg.is_none() && hub_cfg.is_none() {
            return with(
                "Hub",
                object! {
                    "symbol" => "arrow.left.arrow.right",
                    "children" => Json::Array(vec![
                        leaf(detail),
                        separator(),
                        unconfigured_folder_row,
                        unconfigured_webdav_row,
                        unconfigured_hub_row,
                    ]),
                },
            );
        }
        // Only count & list fresh (< 2d) devices so 多设备 matches the homepage switcher (`DEV-6`).
        let others = self.fresh_other_devices();
        let now = now();
        let mut any_error = false;
        let mut children = vec![leaf(detail), separator()];
        if let Some(root) = &folder_root {
            let folder = root.parent().map(|folder| folder.to_string_lossy().into_owned()).unwrap_or_default();
            let shown = folder.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(&folder).to_string();
            children.push(with(
                "同步文件夹",
                object! {
                    "symbol" => "folder",
                    "value" => shown,
                    "statusLight" => "ok",
                    "children" => Json::Array(vec![
                        object! { "label" => folder, "verbatim" => true, "children" => Json::Array(vec![]) }.into(),
                        separator(),
                        with("更改同步文件夹…", object! { "symbol" => "folder", "action" => action(&["choose-sync-folder"]) }),
                        with("停止同步文件夹", object! { "symbol" => "trash", "action" => action(&["clear-sync-folder"]) }),
                    ]),
                },
            ));
        } else {
            children.push(unconfigured_folder_row);
        }
        if let Some(cfg) = &webdav_cfg {
            let sync_state = crate::webdav::load_sync_state(Path::new(&self.cache_dir));
            let last_err = sync_state.get("lastError").and_then(Json::as_str);
            let last_ok = sync_state.get("lastOkAt").and_then(Json::number);
            if last_err.is_some() {
                any_error = true;
            }
            let dav_status_leaf = if let Some(err) = last_err {
                leaf(err)
            } else if let Some(ok_at) = last_ok {
                let mins = ((now - ok_at).max(0.0) / 60.0) as i64;
                if mins < 1 { leaf("刚刚同步") } else { leaf(&format!("{mins} 分钟前同步")) }
            } else {
                leaf("待同步")
            };
            children.push(with(
                "WebDAV 同步",
                object! {
                    "symbol" => "icloud",
                    "value" => if last_err.is_some() { "同步失败" } else { "已连接" },
                    "statusLight" => if last_err.is_some() { "fail" } else { "ok" },
                    "children" => Json::Array(vec![
                        object! { "label" => cfg.display_url(), "verbatim" => true, "children" => Json::Array(vec![]) }.into(),
                        dav_status_leaf,
                        separator(),
                        with("修改 WebDAV 配置…", object! { "symbol" => "icloud", "action" => action(&["configure-webdav"]) }),
                        with("立即同步 WebDAV", object! { "symbol" => "arrow.clockwise", "action" => action(&["sync-webdav-now"]) }),
                        with("停用 WebDAV 同步", object! { "symbol" => "trash", "action" => action(&["clear-webdav"]) }),
                    ]),
                },
            ));
        } else {
            children.push(unconfigured_webdav_row);
        }
        if let Some(cfg) = &hub_cfg {
            let sync_state = crate::hub_sync::load_sync_state(Path::new(&self.cache_dir));
            // A heartbeat failing since the last good one is the Hub's error too (UX-3).
            let hub_err = crate::hub_sync::hub_error(Path::new(&self.cache_dir), cfg);
            let last_err = hub_err.as_deref();
            let last_ok = sync_state.get("lastOkAt").and_then(Json::number);
            if last_err.is_some() {
                any_error = true;
            }
            let hub_status_leaf = if let Some(err) = last_err {
                leaf(err)
            } else if let Some(ok_at) = last_ok {
                let mins = ((now - ok_at).max(0.0) / 60.0) as i64;
                if mins < 1 { leaf("刚刚同步") } else { leaf(&format!("{mins} 分钟前同步")) }
            } else {
                leaf("待同步")
            };
            // One link, the Hub's own address. From this computer it carries the upload key, which the board keeps for
            // its tab only to manage devices (UX-10), once the Hub has said it takes it off the address: an older Hub
            // would leave the key showing in the address bar. Only this Hub's word counts: another's, answered while the
            // connection was being changed, would put the key on a Hub that may leave it there (R17-01).
            let hub_version = crate::hub_sync::hub_pacing(Path::new(&self.cache_dir), cfg)
                .get("hubVersion")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string();
            let takes_key = !hub_version.is_empty();
            // The Hub behind the newest release this computer knows of (its own update check, or this computer's own
            // version when the check hasn't said a newer one: turned off, not run yet; R15-18): said here, with the
            // way to update it, since a Hub doesn't update itself.
            let checked = self.read_cache("self_update").get("payload").and_then(|p| p.get("latest")).cloned();
            let own = Json::from(crate::VERSION);
            let release = match (version_tuple(checked.as_ref()), version_tuple(Some(&own))) {
                (Some(checked_version), Some(own_version)) if checked_version >= own_version => checked,
                (_, Some(_)) => Some(own),
                _ => checked,
            };
            let hub_behind =
                match (version_tuple(Some(&Json::from(hub_version.as_str()))), version_tuple(release.as_ref())) {
                    (Some(hub), Some(latest)) => hub < latest,
                    _ => false,
                };
            let board = if takes_key {
                format!("{}/#admin={}", cfg.base_url(), crate::runtime::quote(&cfg.token))
            } else {
                cfg.base_url()
            };
            let mut rows = vec![
                object! { "label" => cfg.display_url(), "verbatim" => true, "children" => Json::Array(vec![]) }.into(),
                hub_status_leaf,
            ];
            if hub_behind {
                let latest = py::str(release.as_ref());
                rows.push(with(
                    &format!("Hub 可更新到 {latest}"),
                    object! {
                        "symbol" => "arrow.down.circle",
                        "detail" => format!("现在 {hub_version}；在服务器上拉取新镜像、重启容器即可，记录和 Key 都保留"),
                        "href" => format!("{}/blob/main/docker/hub/README.md#%E6%9B%B4%E6%96%B0-hub", crate::self_update::REPOSITORY),
                    },
                ));
            }
            // SwiftBar reports on the plugin timer and always sends live=false.
            if self.mac_app || self.is_desktop() {
                rows.push(with(
                    "允许在 Hub 上实时查看",
                    object! { "checked" => cfg.live,
                    "action" => action(&["set-hub-live", if cfg.live { "false" } else { "true" }]) },
                ));
            } else {
                // Said here rather than only as 不支持实时 on the Hub's page (UX-22).
                rows.push(leaf("SwiftBar 版随插件刷新上报，约几分钟一次，不支持在 Hub 上实时查看"));
            }
            rows.extend([
                separator(),
                with("修改 Hub 连接…", object! { "symbol" => "server.rack", "action" => action(&["configure-hub"]) }),
                with("立即同步 Hub", object! { "symbol" => "arrow.clockwise", "action" => action(&["sync-hub-now"]) }),
                // Said for what it is when it carries the key (用户：应该写成以管理模式打开网页看板。提示一下这个会自动加上那个上报key).
                if takes_key {
                    with(
                        "以管理模式打开网页看板",
                        object! { "symbol" => "arrow.up.right", "href" => board,
                        "detail" => "自动带上上报 Key：实时不会暂停，也能移除设备" },
                    )
                } else {
                    with("打开网页看板", object! { "symbol" => "arrow.up.right", "href" => board })
                },
                with(
                    "复制上报 Key",
                    object! { "symbol" => "doc.on.doc", "detail" => "其他电脑接入这个 Hub、或在手机看板上移除设备时填",
                    "action" => action(&["copy-hub-key"]) },
                ),
                with("断开自建 Hub", object! { "symbol" => "trash", "action" => action(&["clear-hub"]) }),
            ]);
            children.push(with(
                "自建 Hub",
                object! {
                    "symbol" => "server.rack",
                    "value" => if last_err.is_some() { "同步失败" } else if hub_behind { "Hub 可更新" } else { "已连接" },
                    "statusLight" => if last_err.is_some() { "fail" } else { "ok" },
                    "children" => Json::Array(rows),
                },
            ));
        } else {
            children.push(unconfigured_hub_row);
        }
        children.push(with(
            "本机名称…",
            object! { "symbol" => "pencil", "value" => self.device_name(), "action" => action(&["set-device-name"]) },
        ));
        children.push(separator());
        // The computers combined, each with when it last synced. Which one's figures show is the homepage's menu
        // beside the amount, not a second choice here.
        if others.is_empty() {
            children.push(leaf("其他电脑连上同一目录、WebDAV 或自建 Hub 后会出现在这里"));
        }
        for device in &others {
            let written = device.get("updatedAt").and_then(Json::number).unwrap_or(0.0);
            let minutes = ((now - written).max(0.0) / 60.0) as i64;
            let ago = if minutes < 1 {
                "刚刚同步".to_string()
            } else if minutes < 60 {
                format!("{minutes} 分钟前同步")
            } else if minutes < 48 * 60 {
                format!("{} 小时前同步", minutes / 60)
            } else {
                format!("{} 天前同步", minutes / 1440)
            };
            let tools: Vec<String> = device
                .get("ranges")
                .and_then(|ranges| ranges.get("month"))
                .and_then(|month| month.get("sources"))
                .and_then(Json::as_object)
                .map(|sources| {
                    preferences::MODULES
                        .iter()
                        .filter(|module| sources.get(module.key).is_some())
                        .map(|module| module.label.clone())
                        .collect()
                })
                .unwrap_or_default();
            // Joined as the time is, so an English panel doesn't show a Chinese 、 between the names.
            let detail = if tools.is_empty() { ago } else { format!("{ago} · {}", tools.join(" · ")) };
            children.push(with(
                &py::str(device.get("name")),
                object! {
                    "symbol" => "desktopcomputer",
                    "statusLight" => "ok",
                    "detail" => detail,
                },
            ));
        }
        let mut fields = object! {
            "symbol" => "arrow.left.arrow.right",
            "statusLight" => if any_error { "fail" } else { "ok" },
            "children" => Json::Array(children),
        };
        if !others.is_empty() {
            fields.insert("value", format!("{} 台电脑", others.len() + 1));
        }
        with("Hub", fields)
    }

    /// 主页顺序: how to change it (drag a row on the homepage, or ⌥↑ ⌥↓), and the way back once it is changed.
    fn home_order_row(&self) -> Json {
        let custom = self.settings().get("homeOrder").and_then(Json::as_array).is_some_and(|order| !order.is_empty());
        // The keys as the keyboard at hand names them: Option's sign on a Mac, Alt elsewhere.
        let keys = if cfg!(target_os = "macos") { "⌥↑ 或 ⌥↓" } else { "Alt+↑ 或 Alt+↓" };
        let mut children = vec![leaf(&format!(
            "在主页按住一行，拖到想要的位置；键盘选中一行后按 {keys}。订阅、API 和其他各自排序，工具卡片按用量排"
        ))];
        if custom {
            children.push(separator());
            children.push(with(
                "恢复默认顺序",
                object! { "symbol" => "arrow.counterclockwise", "action" => action(&["reset-module-order"]) },
            ));
        }
        with(
            "主页顺序",
            object! {
                "symbol" => "arrow.up.arrow.down", "value" => if custom { "自定义" } else { "默认" },
                "children" => Json::Array(children),
            },
        )
    }

    /// The display preferences the panel applies at once. The homepage order is the one in effect, every module in
    /// it: after 恢复默认顺序 that is the default order itself, so the panel puts it back without waiting for the next
    /// snapshot (ORDER-3).
    pub fn presentation_settings(&self) -> Json {
        let settings = self.settings();
        let mut out: Object = ["revision", "visible", "appearance", "theme", "allowCollapse", "expandedProviders"]
            .iter()
            .map(|key| (*key, settings.get(key).cloned().unwrap_or(Json::Null)))
            .collect();
        out.insert("homeOrder", Json::from(preferences::home_order(&settings)));
        out.into()
    }

    /// What Summary counts of today, source by source, and when today was read: the summaries of the sources it adds
    /// (a gateway's carried requests counted once), with the other computers' (多台电脑合并). None until today has
    /// been read for the current calendar day (`WID-5`).
    pub(crate) fn today_counted(&self) -> Option<(f64, Vec<Object>)> {
        let record = self.with_devices("today", self.read_cache(&self.range_cache_name(Some("today"))));
        let bundle = record.get("payload").and_then(Json::as_object).cloned().unwrap_or_default();
        if bundle.get("range") != Some(&Json::from("today")) {
            return None;
        }
        let today_day = crate::tally::local_day(now(), &self.local_zone());
        let cached_day = bundle
            .get("start")
            .and_then(Json::number)
            .map(|start| crate::tally::local_day(start, &self.local_zone()))
            .or_else(|| record.get("day").and_then(Json::as_str).map(String::from));
        if cached_day.as_deref() != Some(today_day.as_str()) {
            return None;
        }
        let at = record.get("fetchedAt").and_then(Json::python_float).unwrap_or(0.0);
        let selected: Vec<Selected> = preferences::MODULES
            .iter()
            .filter(|module| preferences::USAGE.contains(&module.key) && self.module_enabled(module.key))
            .map(|module| {
                (
                    module.key.to_string(),
                    module.label.clone(),
                    bundle.get(module.key).and_then(Json::as_object).cloned().unwrap_or_default(),
                )
            })
            .collect();
        let parts = summary_usage(&selected);
        let summaries = selected
            .iter()
            .filter_map(|(key, _, _)| {
                let usage = parts.get(key)?.get("usage")?.as_object()?;
                if !usage.get("summary").is_some_and(Json::is_truthy) || usage.get("error").is_some_and(Json::is_truthy)
                {
                    return None;
                }
                usage.get("summary")?.as_object().cloned()
            })
            .collect();
        Some((at, summaries))
    }

    /// Today's complete counted breakdown across all synced computers for the macOS desktop widget (`WID-5`, `WID-6`):
    /// validates the cache's calendar day matches today and returns `(devices_count, [(id, label, summary)], any_error)`.
    pub(crate) fn today_widget_breakdown(&self) -> Option<WidgetTodayBreakdown> {
        let record = self.with_devices_scope("today", self.read_cache(&self.range_cache_name(Some("today"))), "all");
        let bundle = record.get("payload").and_then(Json::as_object).cloned().unwrap_or_default();
        if bundle.get("range") != Some(&Json::from("today")) {
            return None;
        }
        let today_day = crate::tally::local_day(now(), &self.local_zone());
        let cached_day = bundle
            .get("start")
            .and_then(Json::number)
            .map(|start| crate::tally::local_day(start, &self.local_zone()))
            .or_else(|| record.get("day").and_then(Json::as_str).map(String::from));
        if cached_day.as_deref() != Some(today_day.as_str()) {
            return None;
        }
        let devices = bundle.get("devices").and_then(Json::integer).map(|n| n + 1).unwrap_or(1);
        let selected: Vec<Selected> = preferences::MODULES
            .iter()
            .filter(|module| preferences::USAGE.contains(&module.key) && self.module_enabled(module.key))
            .map(|module| {
                (
                    module.key.to_string(),
                    module.label.clone(),
                    bundle.get(module.key).and_then(Json::as_object).cloned().unwrap_or_default(),
                )
            })
            .collect();
        let parts = summary_usage(&selected);
        let mut any_error = false;
        let mut rows = Vec::new();
        for (key, label, _) in &selected {
            let Some(usage) = parts.get(key).and_then(|p| p.get("usage")).and_then(Json::as_object) else {
                continue;
            };
            if usage.get("error").is_some_and(Json::is_truthy) {
                any_error = true;
                continue;
            }
            if let Some(summary) = usage.get("summary").and_then(Json::as_object) {
                rows.push((key.clone(), label.clone(), summary.clone()));
            }
        }
        Some((devices, rows, any_error))
    }

    /// The figure beside the star, or "": today's estimate or the tightest subscription window, never a state.
    pub fn menu_bar_value(&self, data: Option<&Object>) -> String {
        let choice = self.settings().get("menuBar").and_then(Json::as_str).unwrap_or("none").to_string();
        if choice == "cost" {
            let Some((_, summaries)) = self.today_counted() else { return String::new() };
            let costs: Vec<f64> =
                summaries.iter().filter_map(|summary| summary_cost_value(summary)?.python_float()).collect();
            if costs.is_empty() {
                return String::new();
            }
            let empty = Object::new();
            let unit = self.currency_unit(data.unwrap_or(&empty));
            let total = costs.iter().sum::<f64>() * unit.get("rate").and_then(Json::python_float).unwrap_or(1.0);
            let symbol = unit.get("symbol").and_then(Json::as_str).unwrap_or("$");
            let figure = if total < 100.0 { format!("{total:.2}") } else { grouped(total.round_ties_even() as i64) };
            return format!("{symbol}{figure}");
        }
        if choice == "quota"
            && let Some(data) = data
        {
            let used = self
                .alert_windows(data, now())
                .into_iter()
                .filter(|window| window.get("current").is_some_and(Json::is_truthy))
                .filter_map(|window| window.get("used").and_then(Json::number))
                .fold(None, |best: Option<f64>, used| {
                    Some(best.map_or(used, |best| if used > best { used } else { best }))
                });
            return used.map(|used| format!("{}%", used.round_ties_even() as i64)).unwrap_or_default();
        }
        String::new()
    }

    /// Everything the panel shows, in the file the panel reads.
    pub fn panel_snapshot(
        &self,
        data: &Object,
        dashboard: Option<Object>,
        options: Option<Vec<Json>>,
        now: f64,
    ) -> Object {
        let dashboard = dashboard
            .unwrap_or_else(|| self.dashboard_payload(data, data.get("range_usage_error").and_then(Json::as_str), now));
        let mut options = options.unwrap_or_else(|| self.module_options(data));
        if self.mac_app {
            options = without_new_bridge(&options);
        }
        let settings = self.settings();
        let range_key = dashboard.get("rangeKey").and_then(Json::as_str).map(String::from);
        let entries = self.resource_panel_entries(data);
        crate::hub_sync::record_local_subscription_snapshots(self, data, &entries, now);
        #[cfg(target_os = "macos")]
        crate::widget::write_snapshot(self, &dashboard, &entries);
        object! {
            "schema" => 1, "project" => object! { "name" => PRODUCT, "url" => "https://github.com/timecatbit/starmeter" },
            "dashboard" => dashboard.clone(), "menuBarText" => self.menu_bar_value(Some(data)),
            "pinInterval" => Json::Int(2),
            "entries" => Json::Array(entries),
            "rangeOptions" => Json::Array(self.range_options(range_key.as_deref())), "moduleOptions" => Json::Array(options),
            "appearance" => settings.get("appearance").cloned().unwrap_or_else(|| Json::from("solid")),
            "theme" => settings.get("theme").cloned().unwrap_or_else(|| Json::from("system")),
            "preferences" => self.presentation_settings(),
            "updateCount" => update_attention_count(&self.update_rows(data)) as i64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub_sync::{HubConfig, save_config};

    /// R15-07: with OpenCodex in use, ChatGPT 订阅's page names each account OpenCodex keeps (read from its cached
    /// payload), each row's action carrying that account's fingerprint.
    #[test]
    fn chatgpt_settings_list_each_opencodex_account_for_its_alias() {
        let root = std::env::temp_dir().join(format!("starmeter-panel-ocx-{}", crate::runtime::random_hex(8)));
        let state = root.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let prefs =
            object! { "schema" => 1, "visible" => Json::from(vec!["chatgpt".to_string(), "opencodex".to_string()]) };
        std::fs::write(state.join("preferences.json"), Json::Object(prefs).serialized()).unwrap();
        let runtime = Runtime::new(
            [
                ("OCX_CACHE_DIR".into(), root.join("cache").to_string_lossy().into_owned()),
                ("OCX_STATE_DIR".into(), state.to_string_lossy().into_owned()),
                ("OCX_HOME".into(), root.join("ocx").to_string_lossy().into_owned()),
                ("CODEX_HOME".into(), root.join("codex").to_string_lossy().into_owned()),
                ("OCX_BASE_URL".into(), "http://127.0.0.1:10100".into()),
            ]
            .into(),
            "starmeter",
        );
        assert_eq!(runtime.chatgpt_source(), "proxy");
        let _ = std::fs::create_dir_all(&runtime.cache_dir);
        let rows = Json::Array(vec![
            object! { "id" => "alpha", "logLabel" => "Alpha" }.into(),
            object! { "id" => "beta", "logLabel" => "Beta" }.into(),
        ]);
        runtime.write_json_cache(
            &runtime.cache_path("accounts"),
            &Json::Object(object! { "schema" => 1, "fetchedAt" => now(), "payload" => object! { "accounts" => rows } }),
        );
        let page = runtime.client_connection_entry("chatgpt").serialized();
        assert!(page.contains("Alpha · 别名…") && page.contains("Beta · 别名…"), "{page}");
        for (idx, id) in ["alpha", "beta"].iter().enumerate() {
            let fp = crate::multi_account::opencodex_account_fingerprint(&runtime, id, idx);
            assert!(page.contains(&format!(r#"["set-account-alias", "chatgpt", "{fp}"]"#)), "{page}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Claude Code's sign-in gone back and forth with the App's account puts a row at the top of Claude 订阅's page
    /// saying why figures can go astray and how to keep the two apart; without it, or with a folder of Claude Code's
    /// own, there is none.
    #[test]
    fn claude_settings_say_when_claude_codes_sign_in_goes_back_and_forth() {
        let root = std::env::temp_dir().join(format!("starmeter-panel-claude-{}", crate::runtime::random_hex(8)));
        let app = root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let (org, user) = ("bbbbbbbb-0000-4000-8000-000000000001", "bbbbbbbb-0000-4000-8000-000000000002");
        std::fs::write(app.join("config.json"), format!(r#"{{"lastKnownAccountUuid":"{user}"}}"#)).unwrap();
        let t = (crate::runtime::now() * 1000.0) as i64;
        std::fs::write(
            app.join("plan-usage-history.json"),
            format!(r#"{{"version":2,"samples":[{{"org":"{org}","t":{t},"u":{{"fh":30,"sd":40}}}}]}}"#),
        )
        .unwrap();
        let mut environment: HashMap<String, String> = [
            ("OCX_CACHE_DIR".into(), root.join("cache").to_string_lossy().into_owned()),
            ("OCX_STATE_DIR".into(), root.join("state").to_string_lossy().into_owned()),
            ("CLAUDE_APP_DATA_DIR".into(), app.to_string_lossy().into_owned()),
        ]
        .into();
        let runtime = Runtime::new(environment.clone(), "starmeter");
        let _ = std::fs::create_dir_all(&runtime.state_dir);
        let page =
            |runtime: &Runtime| runtime.service_connection_entry("claude-subscription", &Object::new()).serialized();
        assert!(!page(&runtime).contains("Claude Code 的登录账号在来回变"));
        let app_fp = crate::multi_account::hash_fingerprint("acct", "claude-subscription", &format!("{org}:{user}"));
        let now = crate::runtime::now();
        for (fp, ago) in [("acct:other", 900.0), (app_fp.as_str(), 600.0), ("acct:other", 300.0)] {
            claude_subscription::note_code_login(&runtime.state_dir, fp, now - ago);
        }
        let shown = page(&runtime);
        assert!(shown.contains("Claude Code 的登录账号在来回变"));
        assert!(shown.find("Claude Code 的登录账号在来回变") < shown.find("Claude Code 登录查询"));
        assert!(
            shown.contains("CLAUDE_CONFIG_DIR") && shown.contains("https://code.claude.com/docs/en/authentication")
        );
        environment.insert("CLAUDE_CONFIG_DIR".into(), root.join("own").to_string_lossy().into_owned());
        assert!(!page(&Runtime::new(environment, "starmeter")).contains("Claude Code 的登录账号在来回变"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hub_live_permission_is_offered_only_by_a_live_capable_host() {
        let root = std::env::temp_dir().join(format!("starmeter-panel-hub-{}", crate::runtime::random_hex(8)));
        let mut runtime = Runtime::new(
            [
                ("OCX_CACHE_DIR".into(), root.join("cache").to_string_lossy().into_owned()),
                ("OCX_STATE_DIR".into(), root.join("state").to_string_lossy().into_owned()),
            ]
            .into(),
            "starmeter",
        );
        let cfg = HubConfig { url: "https://hub.example".into(), token: "fixture".into(), pull: true, live: true };
        save_config(Path::new(&runtime.state_dir), &cfg).unwrap();
        let swiftbar = runtime.devices_row().serialized();
        assert!(swiftbar.contains("sync-hub-now"));
        assert!(!swiftbar.contains("set-hub-live"));
        runtime.mac_app = true;
        assert!(runtime.devices_row().serialized().contains("set-hub-live"));
        // One board link: the plain address until the Hub says it takes the key off it, then with the key.
        assert!(swiftbar.contains("\"https://hub.example\""));
        assert!(!swiftbar.contains("#admin="));
        assert!(swiftbar.contains("打开网页看板") && !swiftbar.contains("以管理模式"));
        let hub_at = |version: &str| {
            crate::hub_sync::note_pacing(Path::new(&runtime.cache_dir), &cfg, "normal", 10, version);
        };
        // A Hub as new as this computer.
        let own = crate::VERSION;
        let parts: Vec<i64> = own.split('.').map(|part| part.parse().unwrap()).collect();
        let ahead = format!("{}.{}.{}", parts[0], parts[1], parts[2] + 1);
        hub_at(own);
        let shown = runtime.devices_row().serialized();
        assert!(shown.contains("https://hub.example/#admin=fixture"));
        assert_eq!(shown.matches("打开网页看板").count(), 1);
        assert!(shown.contains("以管理模式打开网页看板"));
        assert!(shown.contains("自动带上上报 Key"));
        // A Hub behind the newest release this computer knows of is said, with where to read how to update it.
        assert!(!shown.contains("Hub 可更新"));
        let release = |latest: &str| {
            Json::Object(
                object! { "schema" => 1, "fetchedAt" => crate::runtime::now(), "payload" => object! { "latest" => latest } },
            )
        };
        runtime.write_json_cache(&runtime.cache_path("self_update"), &release(&ahead));
        let behind = runtime.devices_row().serialized();
        assert!(behind.contains(&format!("Hub 可更新到 {ahead}")));
        assert!(behind.contains(&format!("现在 {own}")));
        assert!(behind.contains("docker/hub/README.md#%E6%9B%B4%E6%96%B0-hub"));
        runtime.write_json_cache(&runtime.cache_path("self_update"), &release(own));
        assert!(!runtime.devices_row().serialized().contains("Hub 可更新"));
        // R15-18: a Hub behind this computer's own version is behind with no update check to say so (turned off, not
        // run yet, or knowing only an older release).
        hub_at("0.0.1");
        let _ = std::fs::remove_file(runtime.cache_path("self_update"));
        assert!(runtime.devices_row().serialized().contains(&format!("Hub 可更新到 {own}")));
        runtime.write_json_cache(&runtime.cache_path("self_update"), &release("0.0.2"));
        assert!(runtime.devices_row().serialized().contains(&format!("Hub 可更新到 {own}")));
        // Connected to another Hub: the last one's version and its failed heartbeat are forgotten, so the board link
        // carries no key and no error shows until the new Hub answers.
        let cache = Path::new(&runtime.cache_dir);
        crate::hub_sync::record_beat(cache, &cfg, Err("心跳上报失败（HTTP 401）"));
        assert!(runtime.devices_row().serialized().contains("心跳上报失败"));
        crate::hub_sync::forget_hub_replies(cache);
        let fresh = runtime.devices_row().serialized();
        assert!(!fresh.contains("#admin=") && !fresh.contains("以管理模式") && !fresh.contains("Hub 可更新"));
        assert!(!fresh.contains("心跳上报失败"));
        // R17-01: what another Hub answered (a heartbeat out to the one left, come back after the connection changed)
        // says nothing of this one: no key on its link, no error, no update to it.
        let left = HubConfig { url: "https://old-hub.example".into(), ..cfg.clone() };
        crate::hub_sync::note_pacing(cache, &left, "normal", 10, "0.0.1");
        crate::hub_sync::record_beat(cache, &left, Err("心跳上报失败（HTTP 401）"));
        let other = runtime.devices_row().serialized();
        assert!(!other.contains("#admin=") && !other.contains("Hub 可更新") && !other.contains("心跳上报失败"));
        // A record from before the address was kept with it is not this Hub's word either: the next heartbeat says it.
        runtime.write_json_cache(
            &runtime.cache_path("hub-pacing"),
            &Json::Object(object! { "schema" => 1, "mode" => "normal", "next" => 10, "hubVersion" => own }),
        );
        assert!(!runtime.devices_row().serialized().contains("#admin="));
        hub_at(own);
        assert!(runtime.devices_row().serialized().contains("https://hub.example/#admin=fixture"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
