use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use parking_lot::RwLock;
use url::Url;

/// Built-in high-signal ad, tracker, telemetry, and popunder domains.
const DEFAULT_BLOCKED_DOMAINS: &[&str] = &[
    // Google Ads & Analytics
    "doubleclick.net",
    "googleadservices.com",
    "googlesyndication.com",
    "googletagservices.com",
    "googletagmanager.com",
    "google-analytics.com",
    "pagead2.googlesyndication.com",
    "adservice.google.com",
    "adservice.google.ru",
    "tpc.googlesyndication.com",
    // Yandex Ads & Metrika
    "an.yandex.ru",
    "mc.yandex.ru",
    "mc.yandex.com",
    "ads.adfox.ru",
    "banners.adfox.ru",
    "yastatic.net/pcode",
    // Meta / Social Trackers
    "connect.facebook.net",
    "pixel.facebook.com",
    "an.facebook.com",
    "ads-twitter.com",
    "static.ads-twitter.com",
    "analytics.twitter.com",
    "ads.linkedin.com",
    "px.ads.linkedin.com",
    "analytics.tiktok.com",
    "ads.tiktok.com",
    "tr.snapchat.com",
    "ct.pinterest.com",
    // Major Ad Networks & Exchanges
    "adnxs.com",
    "adsrvr.org",
    "amazon-adsystem.com",
    "criteo.com",
    "criteo.net",
    "outbrain.com",
    "taboola.com",
    "pubmatic.com",
    "rubiconproject.com",
    "openx.net",
    "casalemedia.com",
    "indexww.com",
    "bidswitch.net",
    "smartadserver.com",
    "adform.net",
    "adroll.com",
    "advertising.com",
    "adcolony.com",
    "applovin.com",
    "unityads.unity3d.com",
    "mopub.com",
    "inmobi.com",
    "media.net",
    "revcontent.com",
    "mgid.com",
    "propellerads.com",
    "popads.net",
    "popcash.net",
    "exoclick.com",
    "trafficjunky.net",
    "juicyads.com",
    "adsterra.com",
    "hilltopads.net",
    "clickadu.com",
    "adcash.com",
    "zeroredirect.com",
    "zedo.com",
    "serving-sys.com",
    "mathtag.com",
    "turn.com",
    "rlcdn.com",
    "demdex.net",
    "omtrdc.net",
    "2mdn.net",
    "moatads.com",
    "doubleverify.com",
    "adsafeprotected.com",
    "flashtalking.com",
    "innovid.com",
    "teads.tv",
    "spotxchange.com",
    "lijit.com",
    "yieldmo.com",
    "sharethrough.com",
    "triplelift.com",
    "33across.com",
    "gumgum.com",
    "kargo.com",
    "undertone.com",
    "conversantmedia.com",
    "bluekai.com",
    "krxd.net",
    "exelator.com",
    "lotame.com",
    "tapad.com",
    "eyeota.net",
    "agkn.com",
    "quantserve.com",
    "scorecardresearch.com",
    "comscore.com",
    "chartbeat.com",
    "chartbeat.net",
    // Analytics / Telemetry / Session Replay
    "hotjar.com",
    "hotjar.io",
    "fullstory.com",
    "mouseflow.com",
    "crazyegg.com",
    "luckyorange.com",
    "clarity.ms",
    "mixpanel.com",
    "amplitude.com",
    "segment.io",
    "segment.com",
    "heap.io",
    "heapanalytics.com",
    "kissmetrics.com",
    "newrelic.com",
    "nr-data.net",
    "bugsnag.com",
    "sentry-cdn.com",
    "branch.io",
    "app.link",
    "adjust.com",
    "appsflyer.com",
    "kochava.com",
    "singular.net",
    "onesignal.com",
    "pusher.com",
    "browser-intake-datadoghq.com",
    "events.data.microsoft.com",
    "telemetry.mozilla.org",
    // Russian Ad Networks & Counters
    "top-fwz1.mail.ru",
    "ad.mail.ru",
    "r.mail.ru",
    "rs.mail.ru",
    "target.my.com",
    "counter.yadro.ru",
    "counter.rambler.ru",
    "top100.rambler.ru",
    "dsp-rambler.ru",
    "ad.adriver.ru",
    "content.adriver.ru",
    "ssp.adriver.ru",
    "betweendigital.com",
    "ads.betweendigital.com",
    "hybrid.ai",
    "mywidget.ru",
    "marketgid.com",
    "lentainform.com",
    "smi2.ru",
    "directadvert.ru",
    "recreativ.ru",
    "tizerlady.ru",
    "adnow.com",
];

const URL_PATH_SUBSTRINGS: &[&str] = &[
    "/pagead/",
    "/ads/js/",
    "/adserver/",
    "/ad_banner",
    "/popunder",
    "/track_event",
    "/telemetry/collect",
    "doubleclick.net/gampad",
    "googlesyndication.com/pagead",
];

pub struct AdBlocker {
    enabled: AtomicBool,
    total_blocked: AtomicU64,
    domains: RwLock<HashSet<String>>,
    custom_domains: RwLock<HashSet<String>>,
    whitelisted_hosts: RwLock<HashSet<String>>,
}

impl AdBlocker {
    pub fn new(enabled: bool, custom: &[String], whitelisted: &[String]) -> Self {
        let mut domains = HashSet::with_capacity(DEFAULT_BLOCKED_DOMAINS.len());
        for d in DEFAULT_BLOCKED_DOMAINS {
            domains.insert((*d).to_lowercase());
        }
        let mut custom_set = HashSet::new();
        for d in custom {
            let clean = d.trim().to_lowercase();
            if !clean.is_empty() {
                custom_set.insert(clean);
            }
        }
        let mut wl_set = HashSet::new();
        for h in whitelisted {
            let clean = normalize_host(h);
            if !clean.is_empty() {
                wl_set.insert(clean);
            }
        }
        Self {
            enabled: AtomicBool::new(enabled),
            total_blocked: AtomicU64::new(0),
            domains: RwLock::new(domains),
            custom_domains: RwLock::new(custom_set),
            whitelisted_hosts: RwLock::new(wl_set),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn is_site_whitelisted(&self, host: &str) -> bool {
        let clean = normalize_host(host);
        if clean.is_empty() {
            return false;
        }
        self.whitelisted_hosts.read().contains(&clean)
    }

    /// Toggles per-site shield protection. Returns `true` if shield is now ACTIVE for `host`.
    pub fn toggle_site_whitelist(&self, host: &str) -> bool {
        let clean = normalize_host(host);
        if clean.is_empty() {
            return true;
        }
        let mut guard = self.whitelisted_hosts.write();
        if guard.contains(&clean) {
            guard.remove(&clean);
            true
        } else {
            guard.insert(clean);
            false
        }
    }

    pub fn list_whitelisted_hosts(&self) -> Vec<String> {
        let mut list: Vec<String> = self.whitelisted_hosts.read().iter().cloned().collect();
        list.sort();
        list
    }

    pub fn total_blocked(&self) -> u64 {
        self.total_blocked.load(Ordering::Relaxed)
    }

    pub fn set_custom_domains(&self, list: &[String]) {
        let mut guard = self.custom_domains.write();
        guard.clear();
        for d in list {
            let clean = d.trim().to_lowercase();
            if !clean.is_empty() {
                guard.insert(clean);
            }
        }
    }

    pub fn rule_count(&self) -> usize {
        self.domains.read().len() + self.custom_domains.read().len() + URL_PATH_SUBSTRINGS.len()
    }

    /// Checks whether a subresource URL should be blocked.
    /// Never blocks `crimson://` internal pages, main top-level navigations, or whitelisted sites.
    pub fn should_block(&self, url_str: &str, page_host: Option<&str>, is_main_frame_nav: bool) -> bool {
        if !self.is_enabled() || is_main_frame_nav {
            return false;
        }
        if let Some(ph) = page_host {
            if self.is_site_whitelisted(ph) {
                return false;
            }
        }
        if url_str.starts_with("crimson://") || url_str.starts_with("data:") || url_str.starts_with("blob:") {
            return false;
        }

        let Ok(parsed) = Url::parse(url_str) else {
            return false;
        };

        let Some(host) = parsed.host_str() else {
            return false;
        };
        let host_lower = host.to_lowercase();

        // Check domain and every parent suffix (e.g. a.b.doubleclick.net -> b.doubleclick.net -> doubleclick.net)
        {
            let domains = self.domains.read();
            let custom = self.custom_domains.read();
            let mut slice = host_lower.as_str();
            loop {
                if domains.contains(slice) || custom.contains(slice) {
                    self.total_blocked.fetch_add(1, Ordering::Relaxed);
                    return true;
                }
                match slice.find('.') {
                    Some(idx) => slice = &slice[idx + 1..],
                    None => break,
                }
            }
        }

        // Check high-signal ad path patterns
        let lower_url = url_str.to_lowercase();
        for pat in URL_PATH_SUBSTRINGS {
            if lower_url.contains(pat) {
                self.total_blocked.fetch_add(1, Ordering::Relaxed);
                return true;
            }
        }

        false
    }
}

pub fn normalize_host(host: &str) -> String {
    let h = host.trim().to_lowercase();
    h.strip_prefix("www.").unwrap_or(&h).to_string()
}

pub fn extract_web_host(url_str: &str) -> Option<String> {
    if url_str.is_empty() || url_str.starts_with("crimson://") || url_str.starts_with("about:") || url_str.starts_with("data:") {
        return None;
    }
    let parsed = Url::parse(url_str).ok()?;
    let host = parsed.host_str()?;
    let clean = normalize_host(host);
    if clean.is_empty() { None } else { Some(clean) }
}
