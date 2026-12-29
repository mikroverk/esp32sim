// A small switch on every page. The translation catalog and DOM observer are loaded only on demand.
(() => {
  const catalog = new URL('zh-tw.mjs', document.currentScript.src);
  document.addEventListener('DOMContentLoaded', () => {
    const header = document.querySelector('header nav .links') || document.querySelector('body > header');
    if (!header) return;
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'wb-button';
    button.id = 'wbLanguage';
    header.append(button);
    let lang = 'en', apply;
    let wanted = new URLSearchParams(location.search).get('lang');
    if (!wanted) try { wanted = localStorage.getItem('esp32sim-lang'); } catch (_) {}

    function label() {
      button.textContent = lang === 'zh-TW' ? 'English' : '中文';
      button.lang = lang === 'zh-TW' ? 'en' : 'zh-TW';
      button.setAttribute('aria-label', lang === 'zh-TW' ? 'Switch to English' : '切換繁體中文');
    }
    async function select(next, changeUrl) {
      button.disabled = true;
      try {
        if (next === 'zh-TW' && !apply) apply = (await import(catalog.href)).createTranslator();
        apply?.(next);
        lang = next;
        if (changeUrl) {
          const url = new URL(location.href);
          url.searchParams.set('lang', lang);
          history.replaceState(history.state, '', url);
        }
        try { localStorage.setItem('esp32sim-lang', lang); } catch (_) {}
        button.removeAttribute('title');
      } catch (error) {
        button.title = 'Could not load the Chinese translation. Try again.';
        console.warn(button.title, error);
      } finally {
        label();
        button.disabled = false;
      }
    }
    label();
    button.onclick = () => select(lang === 'zh-TW' ? 'en' : 'zh-TW', true);
    select(wanted === 'zh-TW' ? 'zh-TW' : 'en', false);
  });
})();
