// The demo that web/webble/index.html runs in its frame: which pages it may be, how it is fetched, and
// what the frame's copy of its HTML gets first in its <head>.
//
// The frame is same-origin with the launcher and reaches everything of it, and on GitHub Pages that
// origin is shared by every project site of the account. So ?demo= names one of the demos this site
// ships (tools/fetch-webble-demo.sh fetches them) instead of taking a path or a URL, and the page is
// fetched without following a redirect.

/** The demos this site ships, by the name ?demo= takes, and their pages relative to the launcher. */
export const DEMOS = Object.freeze({ 'playbulb-candle': 'demos/playbulb-candle/index.html' });
export const DEFAULT_DEMO = 'playbulb-candle';

/** The page of the demo `name` names (null: the default), resolved against the launcher's URL. Any
 *  other name, a path or URL included, throws: nothing but an entry of `DEMOS` is ever fetched. */
export function demoPage(name, launcher) {
  const key = name ?? DEFAULT_DEMO;
  if (typeof key !== 'string' || !Object.hasOwn(DEMOS, key)) {
    throw new Error(`?demo= names no demo of this site (${Object.keys(DEMOS).join(', ')}): ${JSON.stringify(String(key).slice(0, 100))}`);
  }
  return new URL(DEMOS[key], launcher);
}

/** The demo page's HTML. A redirect is refused (`redirect: 'error'` makes fetch fail), and so is an
 *  answer from any URL but the page's own. */
export async function fetchDemo(page, fetchImpl = globalThis.fetch) {
  let r;
  try {
    r = await fetchImpl(page.href, { redirect: 'error' });
  } catch {
    throw new Error(`the demo ${page.pathname} did not load (it redirected, which is refused, or the site did not answer)`);
  }
  if (r.redirected || (r.url && r.url !== page.href)) throw new Error(`the demo ${page.pathname} was answered from another URL (${r.url})`);
  if (!r.ok) throw new Error(`the demo ${page.pathname}: HTTP ${r.status}${r.status === 404 ? ' — fetch it: tools/fetch-webble-demo.sh' : ''}`);
  return r.text();
}

/** The frame's policy: its scripts, styles, images and other requests come from this site only (the
 *  demo's Google Fonts stylesheet is refused; the page uses none of its icons), and inline scripts and
 *  styles run, as the demo's do. Material Design Lite's own images are data: URLs. */
export const POLICY = "default-src 'self' 'unsafe-inline'; img-src 'self' data:";

/** The demo's HTML as the frame gets it: three tags first in its <head>, the policy, a <base> of its
 *  page for its own files, and the line that calls the launcher's install(window) before the demo's
 *  scripts run. */
export function framed(html, page) {
  const inject = `<meta http-equiv="Content-Security-Policy" content="${POLICY}"><base href="${page.href.replace(/"/g, '%22')}">`
    + '<script>parent.esp32simWebBle.install(window)<\/script>';
  const head = /<head(\s[^>]*)?>/i;
  return head.test(html) ? html.replace(head, (m) => m + inject) : inject + html;
}

/** In the frame, before the demo's scripts run: what the policy refuses goes to `record.blocked`, and
 *  there is no service worker. The demo registers sw.js, which on this origin would cache what it
 *  fetches and delete the origin's other caches, so the call is recorded in `record.serviceWorker`
 *  and its promise never settles (the site serves no sw.js either). */
export function contain(win, record) {
  win.document.addEventListener('securitypolicyviolation', (e) => record.blocked.push(e.blockedURI));
  const workers = win.navigator.serviceWorker;
  if (workers) {
    Object.defineProperty(workers, 'register', { configurable: true, value: (url) => { record.serviceWorker.push(String(url)); return new Promise(() => {}); } });
  }
}
