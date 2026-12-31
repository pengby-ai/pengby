//! Browser settings are a live constraint in addition to ordinary tool permissions.
use haarness_core::{CoreError, CoreResult, PermissionDecision};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserAccess {
    pub browsing: PermissionDecision,
    pub downloads: PermissionDecision,
    pub uploads: PermissionDecision,
}
impl Default for BrowserAccess {
    fn default() -> Self {
        Self {
            browsing: PermissionDecision::Allow,
            downloads: PermissionDecision::Allow,
            uploads: PermissionDecision::Allow,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserSite {
    pub origin: String,
    #[serde(flatten)]
    pub access: BrowserAccess,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserPolicy {
    pub enabled: bool,
    #[serde(default)]
    pub remember_approvals: bool,
    pub defaults: BrowserAccess,
    pub sites: Vec<BrowserSite>,
}
impl Default for BrowserPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            remember_approvals: false,
            defaults: BrowserAccess::default(),
            sites: Vec::new(),
        }
    }
}
impl BrowserPolicy {
    pub fn validate(&mut self) -> CoreResult<()> {
        if self.sites.len() > 200 {
            return Err(CoreError::Invalid(
                "At most 200 browser site rules are supported".into(),
            ));
        }
        let mut origins = std::collections::HashSet::new();
        for site in &mut self.sites {
            site.origin = site_origin(&site.origin)?;
            if !origins.insert(site.origin.clone()) {
                return Err(CoreError::Invalid(
                    "A rule for this site already exists".into(),
                ));
            }
        }
        Ok(())
    }
    /// The policy a call in Yolo is enforced under while it runs: every Ask
    /// is answered, so a link or a redirect to a site nobody decided goes
    /// through, and what is blocked or switched off stays so.
    #[must_use]
    pub fn allow_asks(mut self) -> Self {
        let answer = |access: &mut BrowserAccess| {
            for decision in [
                &mut access.browsing,
                &mut access.downloads,
                &mut access.uploads,
            ] {
                if *decision == PermissionDecision::Ask {
                    *decision = PermissionDecision::Allow;
                }
            }
        };
        answer(&mut self.defaults);
        self.sites
            .iter_mut()
            .for_each(|site| answer(&mut site.access));
        self
    }
    pub fn ensure_enabled(&self) -> CoreResult<()> {
        if self.enabled {
            Ok(())
        } else {
            Err(CoreError::PermissionDenied("Agent browser control is disabled in Settings → Browser. Ask the user to enable it; do not retry browser tools.".into()))
        }
    }
    pub fn decision(&self, method: &str, resource: &str) -> PermissionDecision {
        if !self.enabled {
            return PermissionDecision::Deny;
        }
        let decide = |origin: Option<&str>| {
            let access = origin
                .and_then(|origin| {
                    most_specific(
                        self.sites
                            .iter()
                            .map(|site| (site.origin.as_str(), &site.access)),
                        origin,
                    )
                    .or_else(|| self.www_twin_rule(origin))
                })
                .unwrap_or(&self.defaults);
            match method {
                "files.upload" | "files.drop" => access.uploads,
                "files.get" => access.downloads,
                _ => access.browsing,
            }
        };
        let origin = policy_origin(resource);
        let decision = decide(origin.as_deref());
        // An IPv6 address that carries an IPv4 one reaches that host: the
        // IPv4 address's rule holds too, where it is stricter.
        origin
            .as_deref()
            .and_then(carried_ipv4_origin)
            .map_or(decision, |ipv4| stricter(decision, decide(Some(&ipv4))))
    }
    /// The rule naming `origin`'s `www.` twin. A site mostly answers on one
    /// of the two and redirects the other there, so a rule for either holds
    /// for both unless some rule speaks of `origin` itself.
    fn www_twin_rule(&self, origin: &str) -> Option<&BrowserAccess> {
        let twin = www_twin_of(origin)?;
        self.sites
            .iter()
            .find(|site| site.origin == twin)
            .map(|site| &site.access)
    }
}

/// `origin` on its `www.` twin host (`https://www.example.com` for
/// `https://example.com`, and back). None for an address, a host of one label
/// (`localhost`) and `www.<tld>`. Desktop reads the same (`wwwTwin` in
/// packages/browser-driver/src/policy.ts).
#[must_use]
pub fn www_twin_of(origin: &str) -> Option<String> {
    let mut url = url::Url::parse(origin).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = match url.host()? {
        url::Host::Domain(host) => host.to_owned(),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    let twin = host
        .strip_prefix("www.")
        .map_or_else(|| format!("www.{host}"), str::to_owned);
    if !host.contains('.') || !twin.contains('.') {
        return None;
    }
    url.set_host(Some(&twin)).ok()?;
    Some(url.origin().ascii_serialization())
}

/// A site rule's origin in canonical form: an exact HTTP(S) origin, or one
/// with a leading `*.` subdomain wildcard.
fn site_origin(origin: &str) -> CoreResult<String> {
    let wildcard = origin.starts_with("https://*.") || origin.starts_with("http://*.");
    let parseable = if wildcard {
        origin.replacen("*.", "haarness-wildcard.", 1)
    } else {
        origin.to_owned()
    };
    let mut url = url::Url::parse(&parseable)
        .map_err(|_| CoreError::Invalid("Use a complete http:// or https:// site origin".into()))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(|host| host.contains('*'))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(CoreError::Invalid("Site rules use an exact HTTP(S) origin, including its port, without a path or credentials; only a leading *. subdomain wildcard is supported".into()));
    }
    without_trailing_dot(&mut url);
    let origin = url.origin().ascii_serialization();
    Ok(if wildcard {
        origin.replacen("haarness-wildcard.", "*.", 1)
    } else {
        origin
    })
}

/// The most specific rule for `origin`: an exact origin beats a wildcard,
/// and a longer wildcard beats a shorter one.
fn most_specific<'a, T>(rules: impl Iterator<Item = (&'a str, T)>, origin: &str) -> Option<T> {
    rules
        .filter(|(pattern, _)| matches_origin(pattern, origin))
        .max_by_key(|(pattern, _)| (usize::from(!pattern.contains('*')), pattern.len()))
        .map(|(_, value)| value)
}

/// The HTTP(S) origin of a URL or origin, or `None` for anything else
/// (`about:blank`, opaque documents, the tab inventory). A domain loses its
/// trailing dot, as site rules read it.
#[must_use]
pub fn web_origin(resource: &str) -> Option<String> {
    let url = url::Url::parse(resource).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| site_of(url))
}

/// The origin site rules judge `resource` by, whatever its scheme, or `None`
/// when it is not a URL (the tab inventory).
#[must_use]
pub fn policy_origin(resource: &str) -> Option<String> {
    url::Url::parse(resource).ok().map(site_of)
}

/// `origin` with its host written as the IPv4 address it carries, when the
/// host is an IPv6 address that carries one (`http://[::ffff:a9fe:a9fe]` as
/// `http://169.254.169.254`): a connection to it reaches that IPv4 host.
fn carried_ipv4_origin(origin: &str) -> Option<String> {
    let mut url = url::Url::parse(origin).ok()?;
    let ip = match url.host() {
        Some(url::Host::Ipv6(ip)) => ip,
        _ => return None,
    };
    let ipv4 = haarness_core::embedded_ipv4(ip)?;
    url.set_host(Some(&ipv4.to_string())).ok()?;
    Some(url.origin().ascii_serialization())
}

fn site_of(mut url: url::Url) -> String {
    without_trailing_dot(&mut url);
    url.origin().ascii_serialization()
}

/// Drops the one trailing dot of a fully qualified domain: `example.com.`
/// reaches the same site as `example.com`, so a rule for one must hold for
/// the other. Addresses never keep one; URL parsing already removes it.
fn without_trailing_dot(url: &mut url::Url) {
    let host = match url.host() {
        Some(url::Host::Domain(host)) => host.strip_suffix('.').filter(|host| !host.is_empty()),
        _ => None,
    }
    .map(str::to_owned);
    if let Some(host) = host {
        // The shorter name is still a valid host of the same scheme.
        let _ = url.set_host(Some(&host));
    }
}

/// Wildcards include subdomains only and preserve scheme and port boundaries.
fn matches_origin(pattern: &str, origin: &str) -> bool {
    if pattern == origin {
        return true;
    }
    let Some((prefix, suffix)) = pattern.split_once("*.") else {
        return false;
    };
    origin.strip_prefix(prefix).is_some_and(|host| {
        host.strip_suffix(suffix)
            .is_some_and(|subdomain| subdomain.ends_with('.') && subdomain.len() > 1)
    })
}

/// What Chrome's settings govern. Scripts (`browser_evaluate`) have their own
/// decision, asked even on sites where browsing is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChromeCategory {
    Browsing,
    Downloads,
    Uploads,
    Scripts,
}
impl ChromeCategory {
    pub const ALL: [Self; 4] = [
        Self::Browsing,
        Self::Downloads,
        Self::Uploads,
        Self::Scripts,
    ];
    /// The categories one browser operation needs.
    #[must_use]
    pub fn for_method(method: &str) -> &'static [Self] {
        match method {
            "files.upload" | "files.drop" => &[Self::Uploads],
            "files.get" => &[Self::Downloads],
            "evaluate" => &[Self::Browsing, Self::Scripts],
            _ => &[Self::Browsing],
        }
    }
    /// The wire name, as in `chrome-<category>:<thread>:<origin>`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Browsing => "browsing",
            Self::Downloads => "downloads",
            Self::Uploads => "uploads",
            Self::Scripts => "scripts",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Browsing => "Browsing",
            Self::Downloads => "Downloads",
            Self::Uploads => "Uploads",
            Self::Scripts => "Scripts",
        }
    }
    const fn index(self) -> usize {
        self as usize
    }
}

fn ask() -> PermissionDecision {
    PermissionDecision::Ask
}
fn yes() -> bool {
    true
}
fn decision_value(value: &serde_json::Value) -> Option<PermissionDecision> {
    match value.as_str()? {
        "allow" => Some(PermissionDecision::Allow),
        "ask" => Some(PermissionDecision::Ask),
        "deny" => Some(PermissionDecision::Deny),
        _ => None,
    }
}
/// A newer client may write a value this server does not know: it reads as
/// Ask, the Chrome default, rather than failing every browser call.
fn lenient_decision<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PermissionDecision, D::Error> {
    Ok(
        decision_value(&serde_json::Value::deserialize(deserializer)?)
            .unwrap_or(PermissionDecision::Ask),
    )
}
fn lenient_browser<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<DefaultBrowser, D::Error> {
    Ok(
        match serde_json::Value::deserialize(deserializer)?.as_str() {
            Some("pengby" | "haarness") => DefaultBrowser::Haarness,
            Some("chrome") => DefaultBrowser::Chrome,
            _ => DefaultBrowser::Auto,
        },
    )
}
const fn strictness(decision: PermissionDecision) -> u8 {
    match decision {
        PermissionDecision::Allow => 0,
        PermissionDecision::Ask => 1,
        PermissionDecision::Deny => 2,
    }
}
fn stricter(left: PermissionDecision, right: PermissionDecision) -> PermissionDecision {
    if strictness(right) > strictness(left) {
        right
    } else {
        left
    }
}
fn decision_word(decision: PermissionDecision) -> &'static str {
    match decision {
        PermissionDecision::Allow => "Allow",
        PermissionDecision::Ask => "Ask",
        PermissionDecision::Deny => "Block",
    }
}

/// One Chrome decision per category. Unknown values read as Ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeAccess {
    #[serde(default = "ask", deserialize_with = "lenient_decision")]
    pub browsing: PermissionDecision,
    #[serde(default = "ask", deserialize_with = "lenient_decision")]
    pub downloads: PermissionDecision,
    #[serde(default = "ask", deserialize_with = "lenient_decision")]
    pub uploads: PermissionDecision,
    #[serde(default = "ask", deserialize_with = "lenient_decision")]
    pub scripts: PermissionDecision,
}
impl Default for ChromeAccess {
    fn default() -> Self {
        Self {
            browsing: PermissionDecision::Ask,
            downloads: PermissionDecision::Ask,
            uploads: PermissionDecision::Ask,
            scripts: PermissionDecision::Ask,
        }
    }
}
impl ChromeAccess {
    #[must_use]
    pub fn get(&self, category: ChromeCategory) -> PermissionDecision {
        match category {
            ChromeCategory::Browsing => self.browsing,
            ChromeCategory::Downloads => self.downloads,
            ChromeCategory::Uploads => self.uploads,
            ChromeCategory::Scripts => self.scripts,
        }
    }
    fn from_decisions(decisions: [PermissionDecision; 4]) -> Self {
        Self {
            browsing: decisions[ChromeCategory::Browsing.index()],
            downloads: decisions[ChromeCategory::Downloads.index()],
            uploads: decisions[ChromeCategory::Uploads.index()],
            scripts: decisions[ChromeCategory::Scripts.index()],
        }
    }
    fn browser_access(self) -> BrowserAccess {
        BrowserAccess {
            browsing: self.browsing,
            downloads: self.downloads,
            uploads: self.uploads,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeSite {
    pub origin: String,
    #[serde(flatten)]
    pub access: ChromeAccess,
}
/// Which browser `browser_tabs_open` uses when the model names none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DefaultBrowser {
    /// The Pengby browser while the chat is open in Desktop, otherwise Chrome.
    #[default]
    Auto,
    Haarness,
    Chrome,
}
/// `browser.chrome`: the user's own Chrome. Read leniently, so a value a
/// newer client wrote never breaks this server's browser settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeSettings {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub defaults: ChromeAccess,
    #[serde(default, deserialize_with = "lenient_browser")]
    pub default_browser: DefaultBrowser,
    #[serde(default)]
    pub sites: Vec<ChromeSite>,
}
impl Default for ChromeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            defaults: ChromeAccess::default(),
            default_browser: DefaultBrowser::Auto,
            sites: Vec::new(),
        }
    }
}
impl ChromeSettings {
    /// Stored settings as this server understands them: unknown values read
    /// as defaults, and site rules it cannot use are skipped. `None` when the
    /// value is not settings at all.
    #[must_use]
    pub fn lenient(value: &serde_json::Value) -> Option<Self> {
        let mut settings: Self = match serde_json::from_value(value.clone()) {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "ignoring unreadable browser.chrome settings");
                return None;
            }
        };
        let mut origins = std::collections::HashSet::new();
        settings
            .sites
            .retain_mut(|site| match site_origin(&site.origin) {
                Ok(origin) if origins.len() < 200 && origins.insert(origin.clone()) => {
                    site.origin = origin;
                    true
                }
                _ => {
                    tracing::warn!(origin = site.origin, "ignoring a Chrome site rule");
                    false
                }
            });
        Some(settings)
    }
    /// Settings a client saves: complete, with known values only.
    pub fn strict(value: &serde_json::Value) -> CoreResult<Self> {
        let invalid = |message: &str| CoreError::Invalid(message.into());
        let complete = |access: &serde_json::Value| {
            ChromeCategory::ALL.iter().all(|category| {
                access
                    .get(category.name())
                    .and_then(decision_value)
                    .is_some()
            })
        };
        let object = value
            .as_object()
            .ok_or_else(|| invalid("Chrome settings must be an object"))?;
        if !object
            .get("enabled")
            .is_some_and(serde_json::Value::is_boolean)
            || !object.get("defaults").is_some_and(complete)
            || !matches!(
                object
                    .get("defaultBrowser")
                    .and_then(serde_json::Value::as_str),
                Some("auto" | "pengby" | "haarness" | "chrome")
            )
            || !object.get("sites").is_some_and(|sites| {
                sites.as_array().is_some_and(|sites| {
                    sites.iter().all(|site| {
                        site.get("origin").is_some_and(serde_json::Value::is_string)
                            && complete(site)
                    })
                })
            })
        {
            return Err(invalid(
                "Save complete Chrome settings: enabled, defaults and sites with browsing, downloads, uploads and scripts, and defaultBrowser auto, pengby or chrome",
            ));
        }
        let mut settings: Self =
            serde_json::from_value(value.clone()).map_err(|error| invalid(&error.to_string()))?;
        settings.validate()?;
        Ok(settings)
    }
    pub fn validate(&mut self) -> CoreResult<()> {
        if self.sites.len() > 200 {
            return Err(CoreError::Invalid(
                "At most 200 Chrome site rules are supported".into(),
            ));
        }
        let mut origins = std::collections::HashSet::new();
        for site in &mut self.sites {
            site.origin = site_origin(&site.origin)?;
            if !origins.insert(site.origin.clone()) {
                return Err(CoreError::Invalid(
                    "A rule for this site already exists".into(),
                ));
            }
        }
        Ok(())
    }
}

/// The policy an extension host enforces: every layer folded into one rule
/// list where the most specific rule wins, exactly as `BrowserPolicy` reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromePolicy {
    pub enabled: bool,
    pub defaults: ChromeAccess,
    pub sites: Vec<ChromeSite>,
}
impl Default for ChromePolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            defaults: ChromeAccess::default(),
            sites: Vec::new(),
        }
    }
}
impl ChromePolicy {
    #[must_use]
    pub fn decision(&self, category: ChromeCategory, resource: &str) -> PermissionDecision {
        if !self.enabled {
            return PermissionDecision::Deny;
        }
        let decide = |origin: Option<&str>| {
            origin
                .and_then(|origin| {
                    most_specific(
                        self.sites
                            .iter()
                            .map(|site| (site.origin.as_str(), &site.access)),
                        origin,
                    )
                })
                .unwrap_or(&self.defaults)
                .get(category)
        };
        let origin = web_origin(resource);
        let decision = decide(origin.as_deref());
        // As for the agent's browser: the IPv4 address's rule holds too.
        origin
            .as_deref()
            .and_then(carried_ipv4_origin)
            .map_or(decision, |ipv4| stricter(decision, decide(Some(&ipv4))))
    }
    /// The strictest decision across what one browser operation needs.
    #[must_use]
    pub fn method_decision(&self, method: &str, resource: &str) -> PermissionDecision {
        ChromeCategory::for_method(method)
            .iter()
            .map(|category| self.decision(*category, resource))
            .fold(PermissionDecision::Allow, stricter)
    }
    /// The three-category policy Chrome's page filter enforces.
    #[must_use]
    pub fn browser_policy(&self) -> BrowserPolicy {
        BrowserPolicy {
            enabled: self.enabled,
            remember_approvals: true,
            defaults: self.defaults.browser_access(),
            sites: self
                .sites
                .iter()
                .map(|site| BrowserSite {
                    origin: site.origin.clone(),
                    access: site.access.browser_access(),
                })
                .collect(),
        }
    }
}

/// The sites a person set to Ask in Chrome by name, with the kinds of access
/// it is for: they want to be asked there, so Auto's reviewer leaves those to
/// them, where it answers for a site that asks only by default. Kept beside
/// [`ChromePolicy`], which drops a rule that repeats the default: adding one
/// changes no decision, and so interrupts no call under way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChromePins(Vec<(String, [bool; 4])>);
impl ChromePins {
    /// From the layers that hold Chrome's own rules: the site rule each
    /// applies at a site counts, never a default.
    fn new(layers: &[Layer]) -> Self {
        let mut pins: Vec<(String, [bool; 4])> = Vec::new();
        for (origin, _) in layers.iter().flat_map(|layer| &layer.sites) {
            if pins.iter().any(|(known, _)| known == origin) {
                continue;
            }
            let at = representative(origin);
            let asks = ChromeCategory::ALL.map(|category| {
                layers
                    .iter()
                    .any(|layer| layer.site_rule(&at, category) == Some(PermissionDecision::Ask))
            });
            pins.push((origin.clone(), asks));
        }
        Self(pins)
    }
    /// Whether `origin` was set to Ask for `category` by name. As a block
    /// does, a rule holds for the IPv6 addresses that carry its IPv4 one; and
    /// one for `example.com` holds for `www.example.com` (and back) where no
    /// rule names that one, as sites answer on both.
    #[must_use]
    pub fn asks(&self, category: ChromeCategory, origin: &str) -> bool {
        let named = |origin: &str| {
            most_specific(
                self.0.iter().map(|(site, asks)| (site.as_str(), asks)),
                origin,
            )
            .map(|asks| asks[category.index()])
        };
        named(origin)
            .or_else(|| {
                let twin = www_twin_of(origin)?;
                let (_, asks) = self.0.iter().find(|(site, _)| *site == twin)?;
                Some(asks[category.index()])
            })
            .unwrap_or_default()
            || carried_ipv4_origin(origin)
                .and_then(|ipv4| named(&ipv4))
                .unwrap_or_default()
    }
}

/// Why agents may not use Chrome although its own switch is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ChromeBlock {
    /// Agent browser control is off in some configuration layer.
    BrowserControl,
    /// A project's settings turn Chrome off.
    Project,
}

/// One thing a project's settings tightened in Chrome, for clients to put
/// into words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChromeRestriction {
    /// The project turns Chrome off.
    Off,
    /// A stricter default for one category.
    Default {
        category: ChromeCategory,
        decision: PermissionDecision,
    },
    /// A stricter decision for one category on one site.
    Site {
        origin: String,
        category: ChromeCategory,
        decision: PermissionDecision,
    },
}
impl ChromeRestriction {
    /// The restriction in English, for clients that show the server's words.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Off => "Chrome is turned off for this project.".to_owned(),
            Self::Default { category, decision } => {
                format!(
                    "{}: {} by default",
                    category.label(),
                    decision_word(*decision)
                )
            }
            Self::Site {
                origin,
                category,
                decision,
            } => format!(
                "{} on {origin}: {}",
                category.label(),
                decision_word(*decision)
            ),
        }
    }
}

/// Everything the broker reads from settings for one decision.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserSettings {
    /// `browser.policy`: the Pengby browser in Desktop.
    pub policy: BrowserPolicy,
    /// The effective policy for the user's Chrome.
    pub chrome: ChromePolicy,
    /// The Chrome sites set to Ask by name.
    pub chrome_pins: ChromePins,
    pub default_browser: DefaultBrowser,
    /// The user turned Chrome off (the global `browser.chrome.enabled`).
    pub chrome_switched_off: bool,
    /// Why Chrome is off although its own switch is on.
    pub chrome_blocked_by: Option<ChromeBlock>,
}
impl From<BrowserPolicy> for BrowserSettings {
    fn from(policy: BrowserPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }
}

/// One configuration layer's say over Chrome. `None` leaves a category to
/// less specific rules and other layers; `Allow` means "no tightening".
#[derive(Clone, Debug, Default)]
struct Layer {
    defaults: [Option<PermissionDecision>; 4],
    sites: Vec<(String, [Option<PermissionDecision>; 4])>,
}
impl Layer {
    fn settings(settings: &ChromeSettings) -> Self {
        let all =
            |access: &ChromeAccess| ChromeCategory::ALL.map(|category| Some(access.get(category)));
        Self {
            defaults: all(&settings.defaults),
            sites: settings
                .sites
                .iter()
                .map(|site| (site.origin.clone(), all(&site.access)))
                .collect(),
        }
    }
    /// A project's `browser.chrome`: only what it spells out, to tighten.
    fn project(value: &serde_json::Value) -> Self {
        let decisions = |access: &serde_json::Value| {
            ChromeCategory::ALL.map(|category| access.get(category.name()).and_then(decision_value))
        };
        Self {
            defaults: value.get("defaults").map_or([None; 4], decisions),
            sites: value
                .get("sites")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|site| {
                    let origin = site_origin(site.get("origin")?.as_str()?).ok()?;
                    Some((origin, decisions(site)))
                })
                .collect(),
        }
    }
    /// A layer's shared `browser.policy`: where it blocks, Chrome blocks
    /// too (scripts follow browsing); what it allows or asks says nothing.
    fn shared(policy: &BrowserPolicy) -> Self {
        let blocks = |access: &BrowserAccess| {
            let block = |decision| {
                Some(if decision == PermissionDecision::Deny {
                    PermissionDecision::Deny
                } else {
                    PermissionDecision::Allow
                })
            };
            [
                block(access.browsing),
                block(access.downloads),
                block(access.uploads),
                block(access.browsing),
            ]
        };
        if !policy.enabled {
            return Self {
                defaults: [Some(PermissionDecision::Deny); 4],
                sites: Vec::new(),
            };
        }
        Self {
            defaults: blocks(&policy.defaults),
            sites: policy
                .sites
                .iter()
                .map(|site| (site.origin.clone(), blocks(&site.access)))
                .collect(),
        }
    }
    /// What this layer's site rules say at `origin`, its defaults aside.
    fn site_rule(&self, origin: &str, category: ChromeCategory) -> Option<PermissionDecision> {
        most_specific(
            self.sites.iter().filter_map(|(pattern, decisions)| {
                decisions[category.index()].map(|decision| (pattern.as_str(), decision))
            }),
            origin,
        )
    }
    fn decision(&self, origin: &str, category: ChromeCategory) -> Option<PermissionDecision> {
        self.site_rule(origin, category)
            .or(self.defaults[category.index()])
    }
}

/// A concrete origin that only `pattern` and the rules more general than it
/// match, so one evaluation stands for every origin the pattern covers.
fn representative(pattern: &str) -> String {
    pattern.replacen("*.", "haarness-wildcard.", 1)
}

/// Fold layers into one most-specific-wins rule list. Each site any layer
/// names gets the strictest decision every layer gives at that site, so the
/// folded list decides every origin exactly as evaluating each layer would.
fn fold(layers: &[Layer]) -> (ChromeAccess, Vec<ChromeSite>) {
    let decide = |at: Option<&str>| {
        ChromeCategory::ALL.map(|category| {
            layers
                .iter()
                .fold(PermissionDecision::Allow, |decision, layer| {
                    let own = match at {
                        Some(origin) => layer.decision(origin, category),
                        None => layer.defaults[category.index()],
                    };
                    own.map_or(decision, |own| stricter(decision, own))
                })
        })
    };
    let mut origins: Vec<&str> = Vec::new();
    for layer in layers {
        for (origin, _) in &layer.sites {
            if !origins.contains(&origin.as_str()) {
                origins.push(origin);
            }
        }
    }
    let sites = origins
        .into_iter()
        .map(|origin| ChromeSite {
            origin: origin.to_owned(),
            access: ChromeAccess::from_decisions(decide(Some(&representative(origin)))),
        })
        .collect();
    (ChromeAccess::from_decisions(decide(None)), sites)
}

/// Drop folded rules that decide nothing: a rule whose decisions equal what
/// the rest of the list gives where it applies. Every origin keeps its
/// decision, and a setting that changes no Chrome decision (a Pengby
/// browser Allow or Ask rule, a Chrome rule repeating its default) leaves the
/// policy, and with it every pending Chrome call, untouched.
fn prune(defaults: ChromeAccess, mut sites: Vec<ChromeSite>) -> Vec<ChromeSite> {
    let mut index = 0;
    while index < sites.len() {
        let at = representative(&sites[index].origin);
        let rest = most_specific(
            sites
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, site)| (site.origin.as_str(), site.access)),
            &at,
        )
        .unwrap_or(defaults);
        if rest == sites[index].access {
            sites.remove(index);
        } else {
            index += 1;
        }
    }
    sites
}

/// Chrome's settings after layering: the global layer decides, a project
/// can only tighten it, and blocks in any layer's shared `browser.policy`
/// (or turning agent browser control off) apply to Chrome too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChromeLayering {
    /// Global settings tightened by the project, for Settings to show.
    pub settings: ChromeSettings,
    /// What an extension host enforces.
    pub policy: ChromePolicy,
    /// The sites set to Ask by name, which `policy` may leave out.
    pub pins: ChromePins,
    /// What this project's settings tightened.
    pub restrictions: Vec<ChromeRestriction>,
    /// The global layer's own switch (`browser.chrome.enabled`).
    pub global_enabled: bool,
    /// Why Chrome is off although the global switch is on.
    pub blocked_by: Option<ChromeBlock>,
}
impl ChromeLayering {
    /// `global` is the global layer's `browser.chrome`, `projects` each
    /// project layer's, and `shared` every layer's `browser.policy`.
    #[must_use]
    pub fn new(
        global: Option<&serde_json::Value>,
        projects: &[serde_json::Value],
        shared: &[BrowserPolicy],
    ) -> Self {
        let global = global.and_then(ChromeSettings::lenient).unwrap_or_default();
        let global_layer = Layer::settings(&global);
        let project_layers: Vec<Layer> = projects.iter().map(Layer::project).collect();
        let project_off = projects
            .iter()
            .any(|project| project.get("enabled") == Some(&serde_json::Value::Bool(false)));
        let enabled = global.enabled && !project_off;
        let blocked_by = if !global.enabled {
            None
        } else if shared.iter().any(|policy| !policy.enabled) {
            Some(ChromeBlock::BrowserControl)
        } else if project_off {
            Some(ChromeBlock::Project)
        } else {
            None
        };
        let mut restrictions = Vec::new();
        if global.enabled && !enabled {
            restrictions.push(ChromeRestriction::Off);
        }
        let mut restrict = |restriction: ChromeRestriction| {
            if !restrictions.contains(&restriction) {
                restrictions.push(restriction);
            }
        };
        for layer in &project_layers {
            for category in ChromeCategory::ALL {
                if let Some(decision) = layer.defaults[category.index()]
                    && strictness(decision) > strictness(global.defaults.get(category))
                {
                    restrict(ChromeRestriction::Default { category, decision });
                }
            }
            for (origin, decisions) in &layer.sites {
                for category in ChromeCategory::ALL {
                    let current = global_layer
                        .decision(&representative(origin), category)
                        .unwrap_or(PermissionDecision::Ask);
                    if let Some(decision) = decisions[category.index()]
                        && strictness(decision) > strictness(current)
                    {
                        restrict(ChromeRestriction::Site {
                            origin: origin.clone(),
                            category,
                            decision,
                        });
                    }
                }
            }
        }
        let own: Vec<Layer> = std::iter::once(global_layer.clone())
            .chain(project_layers.iter().cloned())
            .collect();
        let pins = ChromePins::new(&own);
        let (defaults, sites) = fold(&own);
        let settings = ChromeSettings {
            enabled,
            defaults,
            default_browser: global.default_browser,
            sites,
        };
        let all: Vec<Layer> = own
            .into_iter()
            .chain(shared.iter().map(Layer::shared))
            .collect();
        let (defaults, sites) = fold(&all);
        let policy = ChromePolicy {
            enabled: enabled && shared.iter().all(|policy| policy.enabled),
            defaults,
            sites: prune(defaults, sites),
        };
        Self {
            settings,
            policy,
            pins,
            restrictions,
            global_enabled: global.enabled,
            blocked_by,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_site_rule_holds_for_its_www_twin_unless_another_rule_speaks_of_it() {
        use PermissionDecision::{Allow, Ask, Deny};
        let rule = |origin: &str, browsing| BrowserSite {
            origin: origin.into(),
            access: BrowserAccess {
                browsing,
                ..BrowserAccess::default()
            },
        };
        let mut policy = BrowserPolicy {
            sites: vec![
                rule("https://example.com", Allow),
                rule("https://www.closed.example", Deny),
                rule("https://both.example", Allow),
                rule("https://www.both.example", Deny),
                rule("https://wild.example", Allow),
                rule("https://*.wild.example", Deny),
            ],
            ..BrowserPolicy::default()
        };
        policy.defaults.browsing = Ask;
        for (url, decision) in [
            ("https://example.com/a", Allow),
            ("https://www.example.com/a", Allow),
            ("https://closed.example", Deny),
            ("https://both.example", Allow),
            ("https://www.both.example", Deny),
            ("https://www.wild.example", Deny),
            // Only the www twin: no other subdomain, scheme or port.
            ("https://app.example.com", Ask),
            ("http://www.example.com", Ask),
            ("https://www.example.com:8443", Ask),
        ] {
            assert_eq!(policy.decision("navigate", url), decision, "{url}");
        }
        for (origin, twin) in [
            ("https://example.com", Some("https://www.example.com")),
            (
                "https://www.example.com:8443",
                Some("https://example.com:8443"),
            ),
            ("http://localhost:3000", None),
            ("http://127.0.0.1:8080", None),
            ("http://[::1]:8080", None),
            ("https://www.com", None),
            ("about:blank", None),
        ] {
            assert_eq!(www_twin_of(origin).as_deref(), twin, "{origin}");
        }
    }

    #[test]
    fn wildcard_subdomains_are_scoped_and_exact_rules_win() {
        let mut policy = BrowserPolicy::default();
        policy.defaults.browsing = PermissionDecision::Deny;
        policy.sites.push(BrowserSite {
            origin: "https://*.example.test:443".into(),
            access: BrowserAccess::default(),
        });
        let denied = BrowserAccess {
            browsing: PermissionDecision::Deny,
            ..BrowserAccess::default()
        };
        policy.sites.push(BrowserSite {
            origin: "https://private.example.test".into(),
            access: denied,
        });
        policy.validate().unwrap();
        for url in ["https://a.example.test/path", "https://a.b.example.test"] {
            assert_eq!(policy.decision("navigate", url), PermissionDecision::Allow);
        }
        for url in [
            "https://example.test",
            "https://private.example.test",
            "https://a.example.test.evil",
            "http://a.example.test",
            "https://a.example.test:444",
        ] {
            assert_eq!(
                policy.decision("navigate", url),
                PermissionDecision::Deny,
                "{url}"
            );
        }
    }
    #[test]
    fn rules_match_origins_not_prefixes_and_default_ports_are_normalized() {
        let mut policy = BrowserPolicy::default();
        policy.defaults.browsing = PermissionDecision::Ask;
        policy.sites.push(BrowserSite {
            origin: "https://EXAMPLE.test:443/".into(),
            access: BrowserAccess::default(),
        });
        policy.validate().unwrap();
        assert_eq!(
            policy.decision("navigate", "https://example.test/path?q=1"),
            PermissionDecision::Allow
        );
        for url in [
            "https://example.test.evil/path",
            "http://example.test",
            "https://example.test:444",
        ] {
            assert_eq!(policy.decision("navigate", url), PermissionDecision::Ask);
        }
        policy.enabled = false;
        assert_eq!(
            policy.decision("navigate", "https://example.test"),
            PermissionDecision::Deny
        );
    }
    #[test]
    fn rejects_ambiguous_rules_and_validates_flattened_fields() {
        let mut policy: BrowserPolicy = serde_json::from_value(serde_json::json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"deny","uploads":"allow"},"sites":[{"origin":"http://localhost:3000","browsing":"allow","downloads":"ask","uploads":"deny"}]})).unwrap();
        policy.validate().unwrap();
        assert_eq!(
            policy.decision("files.upload", "http://localhost:3000/form"),
            PermissionDecision::Deny
        );
        for origin in [
            "https://example.test/path",
            "https://user@example.test",
            "https://example.*.test",
            "file:///tmp/foo",
        ] {
            policy.sites[0].origin = origin.into();
            assert!(policy.validate().is_err(), "{origin}");
        }
    }

    /// The cases the browser hosts run too (`packages/browser-driver/tests`).
    #[test]
    fn shared_site_cases_decide_alike_in_both_browsers_including_trailing_dots() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../packages/browser-driver/tests/site-rules.cases.json"
        ))
        .unwrap();
        let decision = |value: &serde_json::Value| decision_value(value).unwrap();
        let defaults = decision(&cases["policy"]["defaults"]);
        let mut policy = BrowserPolicy {
            defaults: BrowserAccess {
                browsing: defaults,
                ..BrowserAccess::default()
            },
            sites: cases["policy"]["sites"]
                .as_array()
                .unwrap()
                .iter()
                .map(|site| BrowserSite {
                    origin: site["origin"].as_str().unwrap().into(),
                    access: BrowserAccess {
                        browsing: decision(&site["browsing"]),
                        ..BrowserAccess::default()
                    },
                })
                .collect(),
            ..BrowserPolicy::default()
        };
        policy.validate().unwrap();
        let chrome = ChromePolicy {
            enabled: true,
            defaults: ChromeAccess {
                browsing: defaults,
                ..ChromeAccess::default()
            },
            sites: policy
                .sites
                .iter()
                .map(|site| ChromeSite {
                    origin: site.origin.clone(),
                    access: ChromeAccess {
                        browsing: site.access.browsing,
                        ..ChromeAccess::default()
                    },
                })
                .collect(),
        };
        let mut checked = 0;
        for (word, expected) in [
            ("deny", PermissionDecision::Deny),
            ("ask", PermissionDecision::Ask),
            ("allow", PermissionDecision::Allow),
        ] {
            for url in cases["browsing"][word].as_array().unwrap() {
                let url = url.as_str().unwrap();
                assert_eq!(policy.decision("navigate", url), expected, "{url}");
                assert_eq!(
                    chrome.decision(ChromeCategory::Browsing, url),
                    expected,
                    "Chrome: {url}"
                );
                checked += 1;
            }
        }
        assert!(checked > 30);
        // The server judges an address with credentials by its origin.
        for case in cases["userinfo"].as_array().unwrap() {
            let mut url = url::Url::parse(case["url"].as_str().unwrap()).unwrap();
            url.set_username(case["username"].as_str().unwrap())
                .unwrap();
            url.set_password(Some(case["password"].as_str().unwrap()).filter(|p| !p.is_empty()))
                .unwrap();
            let origin = case["origin"].as_str().unwrap();
            assert_eq!(web_origin(url.as_str()).as_deref(), Some(origin), "{url}");
            assert_eq!(
                policy.decision("navigate", url.as_str()),
                policy.decision("navigate", origin),
                "{url}"
            );
        }
    }

    #[test]
    fn rules_spelled_with_a_trailing_dot_are_the_site_without_it() {
        for (rule, canonical) in [
            ("https://blocked.example.", "https://blocked.example"),
            (
                "https://Blocked.Example.:8443/",
                "https://blocked.example:8443",
            ),
            ("https://*.evil.example.", "https://*.evil.example"),
            ("http://localhost.:3000", "http://localhost:3000"),
        ] {
            assert_eq!(site_origin(rule).unwrap(), canonical, "{rule}");
        }
        assert_eq!(
            web_origin("https://blocked.example./x").as_deref(),
            Some("https://blocked.example")
        );
        assert_eq!(
            policy_origin("https://blocked.example./x").as_deref(),
            Some("https://blocked.example")
        );
        assert_eq!(
            web_origin("http://127.0.0.1./").as_deref(),
            Some("http://127.0.0.1")
        );
        assert_eq!(policy_origin("inventory"), None);
        // Both spellings are one site, so they cannot hold two rules.
        let mut policy = shared(
            serde_json::json!([
                {"origin": "https://blocked.example", "browsing": "deny", "downloads": "deny", "uploads": "deny"},
            ]),
            "allow",
        );
        policy.sites.push(BrowserSite {
            origin: "https://blocked.example.".into(),
            access: BrowserAccess::default(),
        });
        assert!(policy.validate().is_err());
    }

    #[test]
    fn a_rule_for_an_ipv4_address_holds_for_the_ipv6_addresses_that_carry_it() {
        use PermissionDecision::{Allow, Ask, Deny};
        let policy = shared(
            serde_json::json!([
                {"origin": "http://169.254.169.254", "browsing": "deny", "downloads": "deny", "uploads": "deny"},
                {"origin": "http://10.0.0.2", "browsing": "allow", "downloads": "allow", "uploads": "allow"},
            ]),
            "ask",
        );
        let chrome: ChromePolicy = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "defaults": {"browsing": "ask", "downloads": "ask", "uploads": "ask", "scripts": "ask"},
            "sites": [{"origin": "http://169.254.169.254", "browsing": "deny", "downloads": "deny", "uploads": "deny", "scripts": "deny"}],
        }))
        .unwrap();
        for url in [
            "http://169.254.169.254/latest/meta-data",
            "http://[::ffff:169.254.169.254]/latest/meta-data",
            "http://[::ffff:a9fe:a9fe]/latest/meta-data",
            "http://[::a9fe:a9fe]/",
            "http://[64:ff9b::a9fe:a9fe]/",
        ] {
            assert_eq!(policy.decision("navigate", url), Deny, "{url}");
            assert_eq!(
                chrome.decision(ChromeCategory::Browsing, url),
                Deny,
                "Chrome: {url}"
            );
        }
        // Another port is another site, and an allow for the IPv4 address
        // never loosens what holds for its IPv6 spelling.
        assert_eq!(
            policy.decision("navigate", "http://[::ffff:a9fe:a9fe]:8080/"),
            Ask
        );
        assert_eq!(policy.decision("navigate", "http://10.0.0.2/"), Allow);
        assert_eq!(policy.decision("navigate", "http://[::ffff:a00:2]/"), Ask);
        assert_eq!(policy.decision("navigate", "http://[fd00::1]/"), Ask);
    }

    fn shared(sites: serde_json::Value, browsing: &str) -> BrowserPolicy {
        let mut policy: BrowserPolicy = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "defaults": {"browsing": browsing, "downloads": "allow", "uploads": "allow"},
            "sites": sites,
        }))
        .unwrap();
        policy.validate().unwrap();
        policy
    }

    #[test]
    fn chrome_layers_fold_into_one_list_that_decides_like_every_layer() {
        use PermissionDecision::{Allow, Ask, Deny};
        use serde_json::json;
        let global = json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"},"defaultBrowser":"chrome","sites":[
            {"origin":"https://*.google.com","browsing":"allow","downloads":"allow","uploads":"allow","scripts":"allow"},
            {"origin":"https://docs.example.com","browsing":"allow","downloads":"allow","uploads":"allow","scripts":"allow"},
        ]});
        // A shared block, exact and by wildcard, applies to Chrome.
        let blocks = shared(
            json!([
                {"origin":"https://mail.google.com","browsing":"deny","downloads":"allow","uploads":"allow"},
                {"origin":"https://*.example.com","browsing":"deny","downloads":"allow","uploads":"deny"},
                {"origin":"https://open.example.org","browsing":"allow","downloads":"allow","uploads":"allow"},
            ]),
            "allow",
        );
        let layering = ChromeLayering::new(Some(&global), &[], &[blocks]);
        let policy = &layering.policy;
        assert_eq!(
            policy.decision(ChromeCategory::Browsing, "https://drive.google.com"),
            Allow
        );
        assert_eq!(
            policy.decision(ChromeCategory::Browsing, "https://mail.google.com/inbox"),
            Deny
        );
        assert_eq!(
            policy.decision(ChromeCategory::Scripts, "https://mail.google.com"),
            Deny
        );
        assert_eq!(
            policy.decision(ChromeCategory::Downloads, "https://mail.google.com"),
            Allow
        );
        // A wildcard block beats a more specific Chrome allow.
        assert_eq!(
            policy.decision(ChromeCategory::Browsing, "https://docs.example.com"),
            Deny
        );
        assert_eq!(
            policy.decision(ChromeCategory::Uploads, "https://a.example.com"),
            Deny
        );
        // Shared allows say nothing about Chrome.
        assert_eq!(
            policy.decision(ChromeCategory::Browsing, "https://open.example.org"),
            Ask
        );
        assert_eq!(
            policy.decision(ChromeCategory::Browsing, "https://google.com"),
            Ask
        );
        // Chrome's own settings for Settings leave the shared blocks out.
        assert_eq!(layering.settings.default_browser, DefaultBrowser::Chrome);
        assert_eq!(layering.settings.sites.len(), 2);
        assert!(layering.restrictions.is_empty());
        // The page filter's three-category policy reads the same.
        let filter = policy.browser_policy();
        assert!(filter.remember_approvals);
        assert_eq!(filter.decision("navigate", "https://mail.google.com"), Deny);
        assert_eq!(
            filter.decision("navigate", "https://drive.google.com"),
            Allow
        );
        assert_eq!(
            filter.decision("files.upload", "https://a.example.com"),
            Deny
        );
        // A shared default block and turning agent browser control off reach Chrome.
        let layering = ChromeLayering::new(Some(&global), &[], &[shared(json!([]), "deny")]);
        assert_eq!(
            layering
                .policy
                .decision(ChromeCategory::Browsing, "https://drive.google.com"),
            Deny
        );
        let off = BrowserPolicy {
            enabled: false,
            ..BrowserPolicy::default()
        };
        let layering = ChromeLayering::new(Some(&global), &[], std::slice::from_ref(&off));
        assert!(!layering.policy.enabled);
        assert!(layering.settings.enabled);
        assert!(layering.global_enabled);
        assert_eq!(layering.blocked_by, Some(ChromeBlock::BrowserControl));
        // With Chrome's own switch off, that switch is the reason.
        let mut switched_off = global.clone();
        switched_off["enabled"] = json!(false);
        let layering =
            ChromeLayering::new(Some(&switched_off), &[json!({"enabled":false})], &[off]);
        assert!(!layering.global_enabled && !layering.policy.enabled);
        assert_eq!(layering.blocked_by, None);
    }

    #[test]
    fn rules_that_change_no_chrome_decision_leave_its_policy_alone() {
        use PermissionDecision::{Ask, Deny};
        use serde_json::json;
        let global = json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"},"defaultBrowser":"auto","sites":[
            {"origin":"https://*.example.com","browsing":"deny","downloads":"deny","uploads":"deny","scripts":"deny"},
            {"origin":"https://docs.example.com","browsing":"allow","downloads":"ask","uploads":"ask","scripts":"ask"},
        ]});
        let mail = json!({"origin":"https://mail.example.org","browsing":"deny","downloads":"allow","uploads":"allow"});
        let before = ChromeLayering::new(Some(&global), &[], &[shared(json!([mail]), "allow")]);
        // Pengby browser Allow and Ask rules, added, changed or moved.
        for sites in [
            json!([mail, {"origin":"https://news.example.org","browsing":"allow","downloads":"allow","uploads":"allow"}]),
            json!([mail, {"origin":"https://news.example.org","browsing":"ask","downloads":"ask","uploads":"allow"}]),
            json!([
                {"origin":"https://news.example.org","browsing":"allow","downloads":"allow","uploads":"allow"},
                mail,
                {"origin":"https://a.example.com","browsing":"allow","downloads":"allow","uploads":"allow"},
            ]),
        ] {
            let after = ChromeLayering::new(Some(&global), &[], &[shared(sites.clone(), "allow")]);
            assert_eq!(after.policy, before.policy, "{sites}");
        }
        // Nor does a Chrome rule that repeats what already applies.
        let mut repeated = global.clone();
        repeated["sites"]
            .as_array_mut()
            .unwrap()
            .push(json!({"origin":"https://b.example.com","browsing":"deny","downloads":"deny","uploads":"deny","scripts":"deny"}));
        repeated["sites"]
            .as_array_mut()
            .unwrap()
            .push(json!({"origin":"https://plain.example.org","browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"}));
        let after = ChromeLayering::new(Some(&repeated), &[], &[shared(json!([mail]), "allow")]);
        assert_eq!(after.policy, before.policy);
        // A shared block still changes Chrome, and so does a shared Allow
        // that lifts a shared default block where it applies.
        let blocked = ChromeLayering::new(
            Some(&global),
            &[],
            &[shared(
                json!([mail, {"origin":"https://news.example.org","browsing":"deny","downloads":"allow","uploads":"allow"}]),
                "allow",
            )],
        );
        assert_ne!(blocked.policy, before.policy);
        let open = ChromeLayering::new(
            Some(&global),
            &[],
            &[shared(
                json!([{"origin":"https://open.example.org","browsing":"allow","downloads":"allow","uploads":"allow"}]),
                "deny",
            )],
        );
        assert_eq!(
            open.policy
                .decision(ChromeCategory::Browsing, "https://open.example.org"),
            Ask
        );
        assert_eq!(
            open.policy
                .decision(ChromeCategory::Browsing, "https://shut.example.org"),
            Deny
        );
        // Every origin still decides as before.
        for origin in [
            "https://mail.example.org",
            "https://news.example.org",
            "https://docs.example.com",
            "https://a.example.com",
            "https://b.example.com",
            "https://example.com",
            "https://plain.example.org",
        ] {
            for category in ChromeCategory::ALL {
                assert_eq!(
                    after.policy.decision(category, origin),
                    before.policy.decision(category, origin),
                    "{origin}"
                );
            }
        }
    }

    /// What a call in Yolo is held to while it runs: asks are answered, and
    /// nothing else moves.
    #[test]
    fn a_policy_with_its_asks_allowed_keeps_every_block() {
        use PermissionDecision::{Allow, Ask, Deny};
        let access = |browsing, downloads, uploads| BrowserAccess {
            browsing,
            downloads,
            uploads,
        };
        let site = |origin: &str, access| BrowserSite {
            origin: origin.into(),
            access,
        };
        let asking = BrowserPolicy {
            defaults: access(Ask, Deny, Ask),
            sites: vec![
                site("https://shut.example", access(Deny, Ask, Deny)),
                site("https://open.example", access(Allow, Allow, Ask)),
            ],
            ..BrowserPolicy::default()
        };
        let folded = asking.clone().allow_asks();
        assert_eq!(folded.defaults, access(Allow, Deny, Allow));
        assert_eq!(
            folded.sites,
            [
                site("https://shut.example", access(Deny, Allow, Deny)),
                site("https://open.example", access(Allow, Allow, Allow)),
            ]
        );
        assert_eq!(folded.enabled, asking.enabled);
        assert_eq!(folded.remember_approvals, asking.remember_approvals);
        // Where a link or a redirect may lead now.
        for (url, decision) in [
            ("https://anywhere.example/a", Allow),
            ("https://shut.example/a", Deny),
            ("https://www.shut.example/a", Deny),
        ] {
            assert_eq!(folded.decision("navigate", url), decision, "{url}");
        }
        // Switched off stays off.
        let off = BrowserPolicy {
            enabled: false,
            ..asking
        };
        assert!(!off.clone().allow_asks().enabled);
        assert!(off.allow_asks().ensure_enabled().is_err());
    }

    /// The sites a person set to Ask by name, also where that repeats the
    /// default and the policy leaves the rule out.
    #[test]
    fn chrome_pins_are_the_sites_set_to_ask_by_name() {
        use ChromeCategory::{Browsing, Downloads, Scripts, Uploads};
        use serde_json::json;
        let rule = |origin: &str, browsing: &str, scripts: &str| json!({"origin": origin, "browsing": browsing, "downloads": "allow", "uploads": "allow", "scripts": scripts});
        let global = json!({"enabled": true, "defaults": {"browsing": "ask", "downloads": "ask", "uploads": "ask", "scripts": "ask"}, "defaultBrowser": "auto", "sites": [
            rule("https://bank.example", "ask", "deny"),
            rule("https://reads.example", "allow", "ask"),
            rule("https://*.corp.example", "ask", "ask"),
            rule("https://wiki.corp.example", "allow", "allow"),
            rule("https://both.example", "ask", "ask"),
            rule("https://www.both.example", "allow", "allow"),
            rule("http://10.0.0.1", "ask", "ask"),
        ]});
        // A project may set one to Ask as well.
        let project = json!({"sites": [rule("https://shop.example", "ask", "ask")]});
        let layering = ChromeLayering::new(Some(&global), &[project], &[]);
        let pins = &layering.pins;
        for (category, origin, asks) in [
            (Browsing, "https://bank.example", true),
            (Downloads, "https://bank.example", false),
            (Uploads, "https://bank.example", false),
            // A block is no ask.
            (Scripts, "https://bank.example", false),
            // Sites answer on both names, unless a rule names the other.
            (Browsing, "https://www.bank.example", true),
            (Browsing, "https://both.example", true),
            (Browsing, "https://www.both.example", false),
            // Each kind of access on its own.
            (Browsing, "https://reads.example", false),
            (Scripts, "https://reads.example", true),
            // The most specific rule.
            (Browsing, "https://mail.corp.example", true),
            (Browsing, "https://wiki.corp.example", false),
            (Browsing, "https://shop.example", true),
            // The IPv6 address that carries an IPv4 one.
            (Browsing, "http://[::ffff:a00:1]", true),
            // Only the default asks here.
            (Browsing, "https://news.example", false),
            (Browsing, "https://app.bank.example", false),
            (Browsing, "http://bank.example", false),
        ] {
            assert_eq!(pins.asks(category, origin), asks, "{category:?} {origin}");
        }
        assert_eq!(
            layering.policy.decision(Browsing, "https://news.example"),
            PermissionDecision::Ask
        );
        // The policy leaves out a rule that repeats the default, so a chat's
        // running calls go on when one is added; the pin is still known.
        let plain = json!({"enabled": true, "defaults": {"browsing": "ask", "downloads": "ask", "uploads": "ask", "scripts": "ask"}, "defaultBrowser": "auto", "sites": []});
        let mut pinned = plain.clone();
        pinned["sites"] = json!([
            {"origin": "https://bank.example", "browsing": "ask", "downloads": "ask", "uploads": "ask", "scripts": "ask"},
        ]);
        let before = ChromeLayering::new(Some(&plain), &[], &[]);
        let after = ChromeLayering::new(Some(&pinned), &[], &[]);
        assert_eq!(before.policy, after.policy);
        assert!(!before.pins.asks(Browsing, "https://bank.example"));
        assert!(after.pins.asks(Browsing, "https://bank.example"));
        assert!(!ChromePins::default().asks(Browsing, "https://bank.example"));
    }

    #[test]
    fn a_project_only_tightens_chrome() {
        use PermissionDecision::{Allow, Ask, Deny};
        use serde_json::json;
        let global = json!({"enabled":true,"defaults":{"browsing":"allow","downloads":"allow","uploads":"allow","scripts":"ask"},"defaultBrowser":"auto","sites":[
            {"origin":"https://bank.example","browsing":"allow","downloads":"allow","uploads":"allow","scripts":"allow"},
        ]});
        let project = json!({"enabled":true,"defaultBrowser":"chrome","defaults":{"browsing":"allow","scripts":"allow","downloads":"deny"},"sites":[
            {"origin":"https://bank.example","browsing":"ask"},
            {"origin":"https://*.bank.example","uploads":"deny"},
            {"origin":"https://other.example","scripts":"allow"},
        ]});
        let layering = ChromeLayering::new(Some(&global), &[project], &[]);
        let policy = &layering.policy;
        assert_eq!(
            policy.decision(ChromeCategory::Browsing, "https://bank.example"),
            Ask
        );
        assert_eq!(
            policy.decision(ChromeCategory::Scripts, "https://bank.example"),
            Allow
        );
        assert_eq!(
            policy.decision(ChromeCategory::Downloads, "https://bank.example"),
            Deny
        );
        assert_eq!(
            policy.decision(ChromeCategory::Uploads, "https://app.bank.example"),
            Deny
        );
        assert_eq!(
            policy.decision(ChromeCategory::Uploads, "https://bank.example"),
            Allow
        );
        assert_eq!(
            policy.decision(ChromeCategory::Scripts, "https://other.example"),
            Ask
        );
        assert_eq!(
            policy.decision(ChromeCategory::Browsing, "https://news.example"),
            Allow
        );
        // Settings show every rule; the enforced policy drops the one that
        // decides like the defaults.
        let mut sites = policy.sites.clone();
        sites.push(ChromeSite {
            origin: "https://other.example".into(),
            access: policy.defaults,
        });
        assert_eq!(
            layering.settings,
            ChromeSettings {
                enabled: true,
                defaults: policy.defaults,
                default_browser: DefaultBrowser::Auto,
                sites,
            }
        );
        let words = |layering: &ChromeLayering| -> Vec<String> {
            layering
                .restrictions
                .iter()
                .map(ChromeRestriction::describe)
                .collect()
        };
        assert_eq!(
            words(&layering),
            vec![
                "Downloads: Block by default",
                "Browsing on https://bank.example: Ask",
                "Uploads on https://*.bank.example: Block",
            ]
        );
        // Clients get the same restrictions as data, to put into words.
        assert_eq!(
            serde_json::to_value(&layering.restrictions).unwrap(),
            json!([
                {"kind":"default","category":"downloads","decision":"deny"},
                {"kind":"site","origin":"https://bank.example","category":"browsing","decision":"ask"},
                {"kind":"site","origin":"https://*.bank.example","category":"uploads","decision":"deny"},
            ])
        );
        assert!(layering.global_enabled && layering.blocked_by.is_none());
        let layering = ChromeLayering::new(Some(&global), &[json!({"enabled":false})], &[]);
        assert!(!layering.policy.enabled && !layering.settings.enabled);
        assert_eq!(
            words(&layering),
            vec!["Chrome is turned off for this project."]
        );
        assert_eq!(
            serde_json::to_value(&layering.restrictions).unwrap(),
            json!([{"kind":"off"}])
        );
        assert!(layering.global_enabled);
        assert_eq!(layering.blocked_by, Some(ChromeBlock::Project));
        assert_eq!(
            layering
                .policy
                .decision(ChromeCategory::Browsing, "https://news.example"),
            Deny
        );
    }

    #[test]
    fn chrome_settings_read_leniently_and_save_strictly() {
        use serde_json::json;
        let read = ChromeSettings::lenient(&json!({
            "defaults":{"browsing":"allow","scripts":"later"},
            "defaultBrowser":"safari",
            "sites":[{"origin":"https://Example.com:443/","browsing":"deny"},{"origin":"https://example.com"},{"origin":"ftp://example.com"}],
            "unknown": 1,
        }))
        .unwrap();
        assert!(read.enabled);
        assert_eq!(read.defaults.browsing, PermissionDecision::Allow);
        assert_eq!(read.defaults.scripts, PermissionDecision::Ask);
        assert_eq!(read.default_browser, DefaultBrowser::Auto);
        assert_eq!(read.sites.len(), 1);
        assert_eq!(read.sites[0].origin, "https://example.com");
        assert_eq!(read.sites[0].access.downloads, PermissionDecision::Ask);
        assert!(ChromeSettings::lenient(&json!({"sites":"none"})).is_none());
        let complete = json!({"enabled":false,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"deny"},"defaultBrowser":"haarness","sites":[]});
        let saved = ChromeSettings::strict(&complete).unwrap();
        assert!(!saved.enabled);
        assert_eq!(saved.default_browser, DefaultBrowser::Haarness);
        assert_eq!(serde_json::to_value(&saved).unwrap(), complete);
        for incomplete in [
            json!({"enabled":true}),
            json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"later"},"defaultBrowser":"auto","sites":[]}),
            json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"},"defaultBrowser":"safari","sites":[]}),
            json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"},"defaultBrowser":"auto","sites":[{"origin":"https://example.com","browsing":"ask"}]}),
            json!({"enabled":true,"defaults":{"browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"},"defaultBrowser":"auto","sites":[
                {"origin":"https://example.com/path","browsing":"ask","downloads":"ask","uploads":"ask","scripts":"ask"}]}),
        ] {
            assert!(ChromeSettings::strict(&incomplete).is_err(), "{incomplete}");
        }
    }
}
