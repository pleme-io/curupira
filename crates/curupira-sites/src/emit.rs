//! JS emission for the [`crate::profile`] surface.
//!
//! CDP evaluates JavaScript into the page VM by protocol definition, so a
//! browser-driving tool emits JS the way pangea emits Terraform JSON: the
//! meaning is owned in Rust, the target language is a render target. These are
//! pure functions — a plan in, a JS expression out — so what actually runs in
//! someone else's console is unit-testable without a browser.
//!
//! # Every injected value goes through `serde_json::to_string`
//!
//! Never `format!("…'{selector}'…")`. A profile's selectors and text matches are
//! operator-authored strings that routinely contain quotes (`[data-id="x"]`),
//! backslashes, and newlines. Interpolating one raw produces JS that is either a
//! syntax error or — worse — a working expression that does something other than
//! what the profile says, which is indistinguishable from the selector simply
//! not matching. `serde_json::to_string` emits a correctly-escaped JS string
//! literal for any input, so the emitted program means what the profile meant.
//! This is the fleet's typed-emission rule at its narrowest and most concrete.

use serde_json::to_string as js;

/// How a generated read takes text off an element.
///
/// `innerText`, falling back to `textContent`. The difference is not cosmetic:
/// **`textContent` returns the contents of `<style>` and `<script>` elements
/// too.** Measured 2026-08-21 against a real console — a read of its main region
/// came back beginning `@keyframes pulse-dot {`, i.e. a stylesheet presented as
/// page data. `innerText` returns what a person would actually see.
///
/// The trade is real and accepted: `innerText` is layout-dependent, so it is
/// slower and returns nothing for a hidden element. For a console read that is
/// the RIGHT answer — hidden text is not something the operator can see either.
const TEXT_OF: &str = "(e => e ? ((e.innerText !== undefined && e.innerText !== null) ? e.innerText : (e.textContent||'')).trim() : null)";

use crate::error::{Result, SitesError};
use crate::profile::{FetchPath, JsonPointer, Locator, Read, ReadKind, ReadySignal};

fn not_an_element(loc: &Locator) -> SitesError {
    SitesError::Config(format!("{loc:?} names an API path, not an element; only a fetch read uses it"))
}

/// JS expression resolving to the element a [`Locator`] names, or `null`.
///
/// `ButtonText` walks buttons and compares trimmed, case-folded text, matching
/// the driver's existing connect-button behaviour so a profile author does not
/// have to learn two different matching rules.
pub fn emit_locate(loc: &Locator) -> Result<String> {
    Ok(match loc {
        Locator::Fetch(_) => return Err(not_an_element(loc)),
        Locator::Selector(s) => format!("document.querySelector({})", js(s)?),
        Locator::ButtonText(t) => format!(
            "(Array.from(document.querySelectorAll('button,[role=\"button\"],a')) \
             .find(e => (e.textContent||'').trim().toLowerCase() === {}.toLowerCase()) || null)",
            js(t)?
        ),
        Locator::ButtonTextPrefix(t) => format!(
            "(Array.from(document.querySelectorAll('button,[role=\"button\"],a')) \
             .find(e => (e.textContent||'').replace(/\\s+/g,' ').trim().toLowerCase() \
             .startsWith({}.replace(/\\s+/g,' ').trim().toLowerCase())) || null)",
            js(t)?
        ),
        Locator::ButtonTextContains(t) => format!(
            "(Array.from(document.querySelectorAll('button,[role=\"button\"],a')) \
             .find(e => (e.textContent||'').replace(/\\s+/g,' ').trim().toLowerCase() \
             .includes({}.replace(/\\s+/g,' ').trim().toLowerCase())) || null)",
            js(t)?
        ),
    })
}

/// JS expression resolving to every element a [`Locator`] names.
pub fn emit_locate_all(loc: &Locator) -> Result<String> {
    Ok(match loc {
        Locator::Fetch(_) => return Err(not_an_element(loc)),
        Locator::Selector(s) => format!("Array.from(document.querySelectorAll({}))", js(s)?),
        Locator::ButtonText(t) => format!(
            "Array.from(document.querySelectorAll('button,[role=\"button\"],a')) \
             .filter(e => (e.textContent||'').trim().toLowerCase() === {}.toLowerCase())",
            js(t)?
        ),
        Locator::ButtonTextPrefix(t) => format!(
            "Array.from(document.querySelectorAll('button,[role=\"button\"],a')) \
             .filter(e => (e.textContent||'').replace(/\\s+/g,' ').trim().toLowerCase() \
             .startsWith({}.replace(/\\s+/g,' ').trim().toLowerCase()))",
            js(t)?
        ),
        Locator::ButtonTextContains(t) => format!(
            "Array.from(document.querySelectorAll('button,[role=\"button\"],a')) \
             .filter(e => (e.textContent||'').replace(/\\s+/g,' ').trim().toLowerCase() \
             .includes({}.replace(/\\s+/g,' ').trim().toLowerCase()))",
            js(t)?
        ),
    })
}

/// JS expression resolving to `true` once every signal holds.
///
/// An empty signal list yields `true` — navigation alone. That is deliberately
/// permitted (some pages have no stable marker) and deliberately weak; the
/// profile type documents it as such rather than inventing a default marker
/// that would be wrong for most consoles.
pub fn emit_ready_probe(signals: &[ReadySignal]) -> Result<String> {
    if signals.is_empty() {
        return Ok("true".to_string());
    }
    let mut parts = Vec::with_capacity(signals.len());
    for s in signals {
        parts.push(match s {
            ReadySignal::UrlContains(u) => {
                format!("location.href.includes({})", js(u)?)
            }
            ReadySignal::SelectorPresent(sel) => {
                format!("!!document.querySelector({})", js(sel)?)
            }
            ReadySignal::TextPresent(t) => {
                format!("(document.body ? document.body.innerText.includes({}) : false)", js(t)?)
            }
        });
    }
    Ok(format!("({})", parts.join(" && ")))
}

/// JS expression resolving to the JSON value a [`Read`] extracts.
///
/// `Table` walks `tr`/`th,td` rather than assuming a `<table>` element, so an
/// ARIA grid built from divs reads the same as a real table — consoles use both
/// and a profile author should not have to care which.
pub fn emit_read(read: &Read) -> Result<String> {
    if let Some(why) = read.refusal() {
        return Err(SitesError::Config(format!("read '{}': {why}", read.name)));
    }
    if read.fetch().is_some() {
        return Err(SitesError::Config(format!(
            "read '{}' is a fetch read; emit it with emit_fetch",
            read.name
        )));
    }
    let one = emit_locate(&read.locator)?;
    let all = emit_locate_all(&read.locator)?;
    Ok(match &read.kind {
        ReadKind::Text => format!("{TEXT_OF}({one})"),
        ReadKind::TextAll => format!("{all}.map({TEXT_OF})"),
        ReadKind::Count => format!("{all}.length"),
        ReadKind::Attribute(a) => {
            format!("(e => e ? e.getAttribute({}) : null)({one})", js(a)?)
        }
        ReadKind::Table => format!(
            "(root => root ? Array.from(root.querySelectorAll('tr,[role=\"row\"]')) \
             .map(r => Array.from(r.querySelectorAll('th,td,[role=\"cell\"],[role=\"columnheader\"]')) \
             .map({TEXT_OF})).filter(r => r.length) : null)({one})"
        ),
        ReadKind::Json(_) => unreachable!("a json read is a fetch read, refused above"),
    })
}

/// JS that WAITS for the ready signals, rather than merely testing them once.
///
/// Round F1, 2026-08-21, found the gap this closes: `emit_ready_probe` returns a
/// boolean, and nothing in the engine obliged a caller to act on it. Driving a
/// hash-routed console whose content renders 400ms after the URL changes, the
/// probe correctly answered `false` — and the reads ran anyway, returning the
/// PREVIOUS page's DOM. A correct signal that nobody waits on is not a guard.
///
/// Resolves to `{ready, waitedMs, unmet}`. `unmet` names the signals still false
/// at timeout, because "the page never became ready" is useless without knowing
/// WHICH condition never held — that is the difference between a stale selector
/// and a genuinely slow backend.
pub fn emit_ready_wait(signals: &[ReadySignal], timeout_ms: u64, poll_ms: u64) -> Result<String> {
    let mut checks = Vec::with_capacity(signals.len());
    for s in signals {
        let (label, expr) = match s {
            ReadySignal::UrlContains(u) => {
                (format!("url-contains {u}"), format!("location.href.includes({})", js(u)?))
            }
            ReadySignal::SelectorPresent(sel) => {
                (format!("selector-present {sel}"), format!("!!document.querySelector({})", js(sel)?))
            }
            ReadySignal::TextPresent(t) => (
                format!("text-present {t}"),
                format!("(document.body ? document.body.innerText.includes({}) : false)", js(t)?),
            ),
        };
        checks.push(format!("{{label:{}, ok:() => {expr}}}", js(&label)?));
    }
    Ok(format!(
        "(async () => {{ const C=[{}]; const t0=Date.now(); \
         while (Date.now()-t0 < {timeout_ms}) {{ \
           const unmet=C.filter(c=>{{try{{return !c.ok()}}catch(e){{return true}}}}); \
           if (!unmet.length) return {{ready:true, waitedMs:Date.now()-t0, unmet:[]}}; \
           await new Promise(r=>setTimeout(r,{poll_ms})); }} \
         return {{ready:false, waitedMs:Date.now()-t0, \
           unmet:C.filter(c=>{{try{{return !c.ok()}}catch(e){{return true}}}}).map(c=>c.label)}}; }})()",
        checks.join(",")
    ))
}

/// A read that says WHICH of three things happened instead of returning a bare
/// value.
///
/// Round F1 exposed the ambiguity: a read returned `null`, and `null` covered
/// three different worlds — the page had not rendered, the element does not
/// exist on this page, and the element exists but holds nothing. Those need
/// different responses (wait, fix the profile, accept the result), and a caller
/// cannot tell them apart from the value alone.
///
/// Resolves to `{status, value}` where status is `absent` (the locator matched
/// nothing), `empty` (matched, but no content — a FINDING, not an error), or
/// `found`.
pub fn emit_read_checked(read: &Read) -> Result<String> {
    emit_read_bounded(read, DEFAULT_READ_LIMIT)
}

/// Largest read a generated tool returns before truncating.
///
/// Measured 2026-08-21: a real console's log view rendered **249,751
/// characters** of text in one pane. A read of that lands whole in the caller's
/// context — for an agent, that is most of a window spent on one tool result,
/// and for a human it is unreadable. Unbounded reads are not a theoretical risk
/// on consoles; log and event views are exactly what people want to read.
pub const DEFAULT_READ_LIMIT: usize = 20_000;

/// [`emit_read_checked`] with an explicit cap.
///
/// Truncation is REPORTED, never silent: the result carries `truncated`, the
/// original `totalLen` (or `totalItems`), and how much came back. A silently cut
/// answer is worse than a big one, because the caller cannot tell a short log
/// from a truncated one and will reason about the wrong thing.
pub fn emit_read_bounded(read: &Read, limit: usize) -> Result<String> {
    if let Some((path, ptr)) = read.fetch() {
        return emit_fetch_call(path, ptr, limit, &serde_json::Map::new());
    }
    let inner = emit_read(read)?;
    let present = match &read.kind {
        // Count is never "absent": zero IS the answer.
        ReadKind::Count => "true".to_string(),
        ReadKind::TextAll => format!("({}).length > 0", emit_locate_all(&read.locator)?),
        _ => format!("!!{}", emit_locate(&read.locator)?),
    };
    Ok(format!(
        "(() => {{ const present = {present}; const v = {inner}; \
         if (!present) return {{status:'absent', value:null}}; \
         const LIM = {limit}; return {BOUND}(v, LIM); }})()"
    ))
}

/// The shared verdict on a value: `empty` (null, `''`, `[]`, `{}`), or `found`
/// with any cut reported — `totalLen`/`returnedLen` for a string,
/// `totalItems`/`returnedItems` for a list, `totalKeys`/`returnedKeys` for an
/// object.
const BOUND: &str = "((v, LIM) => { \
     const empty = v === null || v === '' || (Array.isArray(v) && v.length === 0) || \
       (typeof v === 'object' && v !== null && !Array.isArray(v) && Object.keys(v).length === 0); \
     if (empty) return {status:'empty', value:v}; \
     if (typeof v === 'string' && v.length > LIM) \
       return {status:'found', truncated:true, totalLen:v.length, returnedLen:LIM, value:v.slice(0,LIM)}; \
     if (Array.isArray(v)) { \
       if (JSON.stringify(v).length > LIM) { \
         const keep = []; let used = 0; \
         for (const row of v) { const r = JSON.stringify(row ?? null); \
           if (used + r.length > LIM) break; keep.push(row); used += r.length; } \
         return {status:'found', truncated:true, totalItems:v.length, returnedItems:keep.length, value:keep}; } } \
     else if (typeof v === 'object' && v !== null) { \
       if (JSON.stringify(v).length > LIM) { \
         const keys = Object.keys(v); const keep = {}; let used = 0; let n = 0; \
         for (const k of keys) { const r = JSON.stringify(k).length + JSON.stringify(v[k] ?? null).length + 2; \
           if (used + r > LIM) break; keep[k] = v[k]; used += r; n++; } \
         return {status:'found', truncated:true, totalKeys:keys.length, returnedKeys:n, value:keep}; } } \
     return {status:'found', truncated:false, value:v}; })";

/// How long a fetch read waits for its answer before it reports blind.
pub const FETCH_TIMEOUT_MS: u64 = 15_000;

/// JS **function** `(async (params) => verdict)` for a fetch read.
///
/// The request is a GET of `path` on the page's own origin with the page's
/// cookies, so it reads exactly what the signed-in operator can read and
/// nothing else; there is no method, header or body to set. Each `{param}` is
/// filled from `params` with `encodeURIComponent`, and the filled URL is checked
/// against `location.origin` again before it is sent.
///
/// The verdict is `found` / `empty` (as [`emit_read_bounded`], plus `{}`),
/// `absent` when the document holds nothing at `pointer`, or `blind` with
/// `http` and `error` when there is no document to judge: a missing param, a
/// non-2xx status, a body that is not JSON, a redirect off the origin, a network
/// error or a timeout. A failed fetch is never `empty`.
pub fn emit_fetch(path: &FetchPath, pointer: &JsonPointer, limit: usize) -> Result<String> {
    let path = FetchPath::parse(path.as_str()).map_err(SitesError::Config)?;
    let pointer = JsonPointer::parse(pointer.as_str()).map_err(SitesError::Config)?;
    let template = js(path.as_str())?;
    let ptr = js(pointer.as_str())?;
    let ms = FETCH_TIMEOUT_MS;
    Ok(format!(
        "(async (P) => {{ const TEMPLATE = {template}; const POINTER = {ptr}; const LIM = {limit}; const MS = {ms}; \
         const blind = (error, http) => ({{status:'blind', http: http === undefined ? null : http, error, value:null}}); \
         const missing = []; \
         const path = TEMPLATE.replace(/\\{{([A-Za-z0-9_]+)\\}}/g, (_, k) => {{ \
           const v = P ? P[k] : undefined; \
           if (typeof v !== 'string' || v === '') {{ missing.push(k); return ''; }} \
           return encodeURIComponent(v); }}); \
         if (missing.length) return blind('missing params: ' + missing.join(', ')); \
         let u; try {{ u = new URL(path, location.origin); }} catch (e) {{ return blind('bad path: ' + path); }} \
         if (u.origin !== location.origin) return blind('refused: ' + path + ' leaves ' + location.origin); \
         const ctl = new AbortController(); const timer = setTimeout(() => ctl.abort(), MS); \
         let r; let text; \
         try {{ \
           r = await fetch(u.pathname + u.search, {{method:'GET', credentials:'same-origin', cache:'no-store', \
             redirect:'follow', signal:ctl.signal, headers:{{Accept:'application/json'}}}}); \
           text = await r.text(); \
         }} catch (e) {{ \
           return blind((e && e.name === 'AbortError') ? 'timeout after ' + MS + ' ms' : 'network: ' + String(e)); \
         }} finally {{ clearTimeout(timer); }} \
         if (r.redirected && new URL(r.url).origin !== location.origin) \
           return blind('redirected off the origin to ' + new URL(r.url).origin, r.status); \
         if (!r.ok) return blind('http ' + r.status + ': ' + text.slice(0, 200), r.status); \
         let v; try {{ v = JSON.parse(text); }} catch (e) {{ \
           return blind('not json (' + (r.headers.get('content-type') || 'no content-type') + '): ' + text.slice(0, 200), r.status); }} \
         if (POINTER !== '') {{ \
           for (const raw of POINTER.slice(1).split('/')) {{ \
             const k = raw.replace(/~1/g, '/').replace(/~0/g, '~'); \
             if (Array.isArray(v)) {{ \
               if (!/^(0|[1-9][0-9]*)$/.test(k) || Number(k) >= v.length) return {{status:'absent', http:r.status, value:null}}; \
               v = v[Number(k)]; \
             }} else if (v !== null && typeof v === 'object' && Object.prototype.hasOwnProperty.call(v, k)) {{ v = v[k]; }} \
             else return {{status:'absent', http:r.status, value:null}}; }} }} \
         return Object.assign({{http:r.status}}, {BOUND}(v, LIM)); }})"
    ))
}

/// [`emit_fetch`] called with these params: a JS expression resolving to the
/// verdict, the shape a test executor evaluates.
pub fn emit_fetch_call(
    path: &FetchPath,
    pointer: &JsonPointer,
    limit: usize,
    params: &serde_json::Map<String, serde_json::Value>,
) -> Result<String> {
    Ok(format!("({})({})", emit_fetch(path, pointer, limit)?, js(params)?))
}

/// JS expression that clicks the located element and resolves to whether it was
/// found. Returning the boolean rather than throwing lets the caller report
/// "control not present" distinctly from "click failed", which on a console that
/// renders controls conditionally is the difference between a stale profile and
/// a permissions problem.
pub fn emit_click(loc: &Locator) -> Result<String> {
    let one = emit_locate(loc)?;
    Ok(format!("(e => {{ if (!e) return false; e.click(); return true; }})({one})"))
}

/// JS expression that focuses the located text box and places the caret at
/// its end, resolving to whether it was found. The text itself is then sent
/// as trusted CDP input, which rich editors accept and synthetic events do not.
pub fn emit_focus(loc: &Locator) -> Result<String> {
    let one = emit_locate(loc)?;
    Ok(format!(
        "(e => {{ if (!e) return false; e.focus(); \
         if (e.isContentEditable) {{ const r = document.createRange(); r.selectNodeContents(e); r.collapse(false); \
         const s = getSelection(); s.removeAllRanges(); s.addRange(r); }} return document.activeElement === e || e.contains(document.activeElement); }})({one})"
    ))
}

pub fn emit_file_target(loc: &Locator) -> Result<String> {
    let one = emit_locate(loc)?;
    Ok(format!("(e => (e instanceof HTMLInputElement && e.type === 'file') ? e : null)({one})"))
}

/// Window key that holds every stream's buffer.
pub const EVENTS_KEY: &str = "__curupiraEvents";

/// Most events a stream buffers between drains; older ones are dropped and
/// counted so a slow reader learns it missed some.
pub const EVENTS_CAP: usize = 500;

/// JS expression that installs (idempotently) an observer for one stream and
/// resolves to `{installed, already, within}`.
pub fn emit_watch_install(s: &crate::profile::EventStream) -> Result<String> {
    let name = js(&s.name)?;
    let within = js(&s.within)?;
    let items = js(&s.items)?;
    let contains = js(&s.contains.iter().map(|c| c.to_lowercase()).collect::<Vec<_>>())?;
    let key = EVENTS_KEY;
    let cap = EVENTS_CAP;
    Ok(format!(
        "(() => {{ const W = window.{key} = window.{key} || {{}}; const n = {name};\n\
         if (W[n] && W[n].observer) return {{ installed: true, already: true, within: true }};\n\
         const root = document.querySelector({within}); if (!root) return {{ installed: false, already: false, within: false }};\n\
         const want = {contains}; const st = W[n] = {{ buf: [], dropped: 0, seen: new WeakSet(), observer: null }};\n\
         const take = el => {{ if (st.seen.has(el)) return; st.seen.add(el);\n\
           const text = (el.innerText || el.textContent || '').trim(); if (!text) return;\n\
           const low = text.toLowerCase(); if (want.length && !want.some(w => low.includes(w))) return;\n\
           st.buf.push({{ at: Date.now(), text: text.slice(0, 4000) }}); if (st.buf.length > {cap}) {{ st.buf.shift(); st.dropped++; }} }};\n\
         root.querySelectorAll({items}).forEach(el => st.seen.add(el));\n\
         st.observer = new MutationObserver(ms => {{ for (const m of ms) for (const node of m.addedNodes) {{\n\
           if (!(node instanceof Element)) continue; if (node.matches({items})) take(node); node.querySelectorAll({items}).forEach(take); }} }});\n\
         st.observer.observe(root, {{ childList: true, subtree: true }});\n\
         return {{ installed: true, already: false, within: true }}; }})()"
    ))
}

/// JS expression that returns and clears one stream's buffer:
/// `{watching, events, dropped}`. `watching: false` means no observer is
/// installed (the page navigated or was never watched), which is not "no events".
pub fn emit_watch_drain(name: &str) -> Result<String> {
    let name = js(name)?;
    let key = EVENTS_KEY;
    Ok(format!(
        "(() => {{ const st = (window.{key} || {{}})[{name}]; if (!st || !st.observer) return {{ watching: false, events: [], dropped: 0 }};\n\
         const events = st.buf.splice(0); const dropped = st.dropped; st.dropped = 0; return {{ watching: true, events, dropped }}; }})()"
    ))
}

/// JS expression that activates an in-page tab by visible text.
pub fn emit_activate_tab(text: &str) -> Result<String> {
    emit_click(&Locator::ButtonText(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_values_are_json_escaped_not_interpolated() {
        // The injection this prevents: a perfectly ordinary attribute selector
        // contains double quotes. Interpolated raw it would terminate the JS
        // string early and produce either a syntax error or a DIFFERENT working
        // expression — the latter being indistinguishable from "no match".
        let loc = Locator::Selector(r#"[data-id="x"]"#.to_string());
        let out = emit_locate(&loc).unwrap();
        assert!(out.contains(r#"\"x\""#), "value must be escaped: {out}");
        assert_eq!(out.matches("document.querySelector(").count(), 1);
    }

    #[test]
    fn a_selector_carrying_a_quote_and_backslash_cannot_break_out() {
        let payload = "a\"); alert(1); //\\";
        let out = emit_locate(&Locator::Selector(payload.to_string())).unwrap();

        // Asserting the payload's TEXT is absent would be the wrong test — it is
        // present, and harmlessly so, because it is escaped. What must hold is
        // that it survives only as DATA: peel the one string literal back off
        // and it must be byte-identical to what went in. If any character had
        // escaped into live syntax, the literal would not round-trip.
        let lit = out
            .strip_prefix("document.querySelector(")
            .and_then(|s| s.strip_suffix(')'))
            .expect("emitted a single querySelector call");
        let back: String = serde_json::from_str(lit).expect("literal is well-formed JSON/JS string");
        assert_eq!(back, payload, "payload must round-trip as pure data");
    }

    #[test]
    fn reads_take_rendered_text_not_stylesheet_contents() {
        // Measured 2026-08-21: a read of a real console's main region returned
        // '@keyframes pulse-dot {' — textContent includes <style> and <script>
        // element contents, so a stylesheet was being handed back as page data.
        for kind in [ReadKind::Text, ReadKind::TextAll] {
            let r = Read {
                name: "t".into(),
                locator: Locator::Selector("main".into()),
                kind,
            };
            let js = emit_read(&r).unwrap();
            assert!(js.contains("innerText"), "must prefer rendered text: {js}");
        }
        let table = Read {
            name: "t".into(),
            locator: Locator::Selector("table".into()),
            kind: ReadKind::Table,
        };
        assert!(emit_read(&table).unwrap().contains("innerText"), "cells too");
    }

    #[test]
    fn a_read_is_bounded_and_says_when_it_truncated() {
        // Measured 2026-08-21: a real console's log pane held 249,751 characters.
        // Returning that whole is most of an agent's context spent on one tool
        // result — and cutting it silently is worse, because a truncated log
        // reads exactly like a short one.
        let r = Read {
            name: "log".into(),
            locator: Locator::Selector("#log".into()),
            kind: ReadKind::Text,
        };
        let js = emit_read_bounded(&r, 100).unwrap();
        assert!(js.contains("truncated:true"), "must report truncation: {js}");
        assert!(js.contains("totalLen"), "must report the original size");
        assert!(js.contains("const LIM = 100"), "must use the given limit");
    }

    #[test]
    fn the_default_limit_is_far_below_a_real_log_pane() {
        assert!(DEFAULT_READ_LIMIT < 249_751, "the measured log pane must not fit");
        assert!(DEFAULT_READ_LIMIT >= 10_000, "but a normal table must");
    }

    #[test]
    fn empty_ready_signals_mean_navigation_alone() {
        assert_eq!(emit_ready_probe(&[]).unwrap(), "true");
    }

    #[test]
    fn ready_signals_are_conjoined() {
        let js = emit_ready_probe(&[
            ReadySignal::UrlContains("/clusters/".to_string()),
            ReadySignal::SelectorPresent(".xterm".to_string()),
        ])
        .unwrap();
        assert!(js.contains(" && "), "{js}");
        assert!(js.contains("location.href.includes"));
        assert!(js.contains("document.querySelector"));
    }

    #[test]
    fn count_read_uses_the_all_form_and_text_read_the_single_form() {
        let count = emit_read(&Read {
            name: "n".into(),
            locator: Locator::Selector(".row".into()),
            kind: ReadKind::Count,
        })
        .unwrap();
        assert!(count.ends_with(".length"), "{count}");
        assert!(count.contains("querySelectorAll"));

        let text = emit_read(&Read {
            name: "t".into(),
            locator: Locator::Selector("h1".into()),
            kind: ReadKind::Text,
        })
        .unwrap();
        assert!(text.contains("querySelector(") && !text.contains("querySelectorAll"));
    }

    #[test]
    fn table_read_handles_aria_grids_not_just_table_elements() {
        let t = emit_read(&Read {
            name: "grid".into(),
            locator: Locator::Selector("#g".into()),
            kind: ReadKind::Table,
        })
        .unwrap();
        assert!(t.contains(r#"role="row""#), "must accept ARIA rows: {t}");
        assert!(t.contains(r#"role="cell""#), "must accept ARIA cells: {t}");
    }

    #[test]
    fn attribute_read_escapes_the_attribute_name_too() {
        let a = emit_read(&Read {
            name: "a".into(),
            locator: Locator::Selector("img".into()),
            kind: ReadKind::Attribute(r#"data-"x"#.to_string()),
        })
        .unwrap();
        assert!(a.contains(r#"getAttribute("data-\"x")"#), "{a}");
    }

    #[test]
    fn click_reports_absence_rather_than_throwing() {
        let c = emit_click(&Locator::ButtonText("Delete".into())).unwrap();
        assert!(c.contains("if (!e) return false"), "{c}");
        assert!(c.contains("e.click()"));
    }

    #[test]
    fn a_prefix_locator_matches_a_label_whose_count_moved() {
        let js = emit_locate(&Locator::ButtonTextPrefix("Pods".into())).unwrap();
        assert!(js.contains("startsWith"), "{js}");
        // and the needle is still escaped data, same rule as everywhere else
        let nasty = emit_locate(&Locator::ButtonTextPrefix("a\"); alert(1); //".into())).unwrap();
        assert!(!nasty.contains("); alert(1); //\"") || nasty.contains("\\\""), "{nasty}");
    }

    fn fetch_read(path: &str, ptr: &str) -> Read {
        Read {
            name: "q".into(),
            locator: Locator::Fetch(FetchPath::parse(path).unwrap()),
            kind: ReadKind::Json(JsonPointer::parse(ptr).unwrap()),
        }
    }

    #[test]
    fn a_fetch_read_is_a_same_origin_get_with_the_session() {
        let r = fetch_read("/api/v1/rules", "/data");
        let (path, ptr) = r.fetch().unwrap();
        let f = emit_fetch(path, ptr, 100).unwrap();
        assert!(f.starts_with("(async (P) =>"), "{f}");
        assert!(f.contains("method:'GET'"), "{f}");
        assert!(f.contains("credentials:'same-origin'"), "{f}");
        assert!(f.contains("u.origin !== location.origin"), "{f}");
        assert!(f.contains("const LIM = 100"), "{f}");
        assert!(!f.contains("method:'POST'") && !f.contains("body:"), "a read sends no body: {f}");
    }

    #[test]
    fn a_failed_fetch_is_blind_never_empty() {
        let r = fetch_read("/api", "");
        let (path, ptr) = r.fetch().unwrap();
        let f = emit_fetch(path, ptr, 100).unwrap();
        for why in ["'http '", "'not json ('", "'network: '", "'timeout after '", "'missing params: '", "'redirected off the origin to '"] {
            assert!(f.contains(why), "{why} must be named: {f}");
        }
        assert!(f.contains("status:'blind'"), "{f}");
        assert!(f.contains("status:'absent'"), "a pointer miss is absent: {f}");
    }

    #[test]
    fn the_fetch_template_and_pointer_are_json_escaped_data() {
        let r = fetch_read("/api/q?query={promql}", "/a~1b");
        let (path, ptr) = r.fetch().unwrap();
        let call = emit_fetch_call(path, ptr, 10, &serde_json::json!({"promql": "up{job=\"x\"}'); alert(1); //"}).as_object().unwrap().clone()).unwrap();
        assert!(call.contains(r#"const TEMPLATE = "/api/q?query={promql}""#), "{call}");
        assert!(call.contains(r#"const POINTER = "/a~1b""#), "{call}");
        let arg = call.rsplit_once(")(").unwrap().1.strip_suffix(')').unwrap();
        let back: serde_json::Value = serde_json::from_str(arg).unwrap();
        assert_eq!(back["promql"], "up{job=\"x\"}'); alert(1); //", "a param stays data");
        assert!(call.contains("encodeURIComponent(v)"), "{call}");
    }

    #[test]
    fn a_fetch_read_through_the_checked_emitter_is_a_call_not_a_dom_read() {
        let js = emit_read_checked(&fetch_read("/api/v1/rules", "")).unwrap();
        assert!(js.starts_with("((async (P) =>") && js.ends_with(")({})"), "{js}");
        assert!(!js.contains("document.querySelector"), "{js}");
    }

    #[test]
    fn emission_refuses_a_fetch_path_that_did_not_come_through_parse() {
        let raw: Read = serde_json::from_value(serde_json::json!({
            "name": "x", "locator": {"fetch": "https://other.example.com/"}, "kind": {"json": ""}
        }))
        .unwrap();
        assert!(emit_read_checked(&raw).is_err());
        let (path, ptr) = raw.fetch().unwrap();
        assert!(emit_fetch(path, ptr, 10).is_err());
        assert!(emit_click(&Locator::Fetch(FetchPath::parse("/api").unwrap())).is_err());
    }

    #[test]
    fn the_shared_bound_reports_a_cut_object_and_counts_an_empty_one() {
        assert!(BOUND.contains("totalKeys") && BOUND.contains("returnedKeys"), "{BOUND}");
        assert!(BOUND.contains("Object.keys(v).length === 0"), "{BOUND}");
    }

    #[test]
    fn button_text_match_is_case_insensitive_both_sides() {
        let c = emit_locate(&Locator::ButtonText("Connect".into())).unwrap();
        assert_eq!(c.matches("toLowerCase()").count(), 2, "both sides folded: {c}");
    }
}
