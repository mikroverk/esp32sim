// Run with Playwright and a served web/ directory. Pass the site root as the first argument.
import assert from 'node:assert/strict';
import { chromium } from 'playwright';
const browser = await chromium.launch({executablePath: process.env.CHROME});
const root = new URL(process.argv[2]);
try {
  const page = await browser.newPage();
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  const catalogRequests = [];
  page.on('request', request => { if (new URL(request.url()).pathname.endsWith('/zh-tw.mjs')) catalogRequests.push(request.url()); });
  await page.setViewportSize({ width:390, height:844 });
  await page.goto(new URL('index.html?lang=en', root).href);
  await page.waitForSelector('#alldemos li');
  assert.equal(await page.innerText('#wbLanguage'), '中文');
  const [headerHeight, heightWithoutSwitch] = await page.locator('header').evaluate(header => {
    const button = header.querySelector('#wbLanguage');
    const height = () => Math.round(header.getBoundingClientRect().height);
    const withSwitch = height();
    button.hidden = true;
    const withoutSwitch = height();
    button.hidden = false;
    return [withSwitch, withoutSwitch];
  });
  assert.equal(headerHeight, heightWithoutSwitch, '390px header must stay on one row');
  console.log('390px landing header:', headerHeight, 'px, no catalog requested in English');
  assert.equal(catalogRequests.length, 0, 'English must not download the catalog');
  await page.click('#wbLanguage');
  await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
  assert.equal(catalogRequests.length, 1);
  await page.click('#wbLanguage');
  await page.waitForFunction(() => document.documentElement.lang === 'en');
  assert.equal(catalogRequests.length, 1);
  await page.setViewportSize({ width:1280, height:800 });
  await page.evaluate(() => localStorage.setItem('esp32sim-lang', 'zh-TW'));
  const previousRequests = catalogRequests.length;
  await page.goto(new URL('index.html?lang=en', root).href);
  await page.waitForSelector('#alldemos li');
  assert.equal(await page.evaluate(() => localStorage.getItem('esp32sim-lang')), 'en');
  assert.equal(catalogRequests.length, previousRequests);

  await page.goto(new URL('index.html?lang=zh-TW', root).href);
  await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
  await page.waitForSelector('#alldemos li');
  assert.equal(await page.getAttribute('html', 'lang'), 'zh-TW');
  assert.match(await page.innerText('h1'), /瀏覽器/);
  const demos = await page.locator('#alldemos a').evaluateAll(nodes => nodes.map(n => [n.href, n.title]));
  assert.ok(demos.length >= 23);
  for (const [, note] of demos) assert.match(note, /[\u4e00-\u9fff]/);
  await page.click('#wbLanguage');
  assert.match(await page.innerText('h1'), /browser/);
  assert.equal(new URL(await page.locator('#alldemos a').first().getAttribute('href'), root).searchParams.get('lang'), 'en');
  await page.click('#wbLanguage');
  // Exercise every manifest without running all firmware images in this UI test.
  await page.route('**/esp32sim.wasm*', route => route.abort());
  for (const [url] of demos) {
    await page.goto(url);
    await page.waitForSelector('.wb-hint', {state:'attached'});
    await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
    assert.equal(await page.getAttribute('html', 'lang'), 'zh-TW', url);
    for (const label of await page.locator('.wb-hint, #wbRail section:first-child .wb-copy').allTextContents())
      assert.match(label, /[\u4e00-\u9fff]/, url + ' ' + label);
    assert.equal(await page.innerText('#clear'), '清除');
    await page.evaluate(() => document.querySelector('#console').textContent = 'clear');
    await page.locator('#wbLanguage').evaluate(el => el.click());
    assert.equal(await page.innerText('#clear'), 'clear');
    assert.equal(await page.textContent('#console'), 'clear');
    await page.locator('#wbLanguage').evaluate(el => el.click());
  }
  // The ORRERY guide mixes text with a literal key label; keep the key unchanged in both languages.
  await page.unrouteAll();
  await page.goto(new URL('run.html?wasm&fw=orrery&lang=zh-TW', root).href);
  await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
  const planets = page.locator('.oh li').filter({ has: page.locator('kbd', { hasText: /^G0$/ }) });
  await planets.waitFor({state:'attached'});
  await page.waitForFunction(() => [...document.querySelectorAll('.oh li')].some(li => li.textContent.includes('螢幕會顯示行星')));
  assert.match(await planets.textContent(), /一分鐘未按鍵後.*G0.*兩次即可立即顯示行星/);
  assert.equal(await planets.locator('kbd').textContent(), 'G0');
  await page.locator('#wbLanguage').evaluate(el => el.click());
  assert.equal(await planets.textContent(), 'After a minute without a key the screen shows the planets; pressing G0 twice shows them at once. Any key brings the page back.');
  await page.locator('#wbLanguage').evaluate(el => el.click());
  await page.route('**/esp32sim.wasm*', route => route.abort());
  await page.goto(new URL('run.html?wasm&fw=c3-hello&lang=zh-TW', root).href);
  await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
  await page.evaluate(() => {
    document.querySelector('#status').textContent = 'boot failed: invalid WiFi configuration (see console)';
    document.querySelector('#netstat').textContent = 't = 1.0 s · ⚠ 0.25 s behind';
  });
  assert.match(await page.textContent('#netstat'), /落後/);
  assert.match(await page.getAttribute('#mosaicomotor', 'title'), /震動馬達/);
  assert.match(await page.textContent('#status'), /Wi-Fi 設定無效/);
  await page.click('#wbLanguage');
  assert.match(await page.textContent('#netstat'), /s behind/);
  assert.equal(await page.getAttribute('#mosaicomotor', 'title'), 'vibration motor (GPIO 8)');
  await page.unrouteAll();
  await page.goto(new URL('webble/?lang=zh-TW', root).href);
  await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
  assert.match(await page.innerText('header b'), /藍牙/);
  assert.match(await page.getAttribute('iframe', 'title'), /藍牙/);
  const connect = page.frameLocator("#demo").locator("#connect");
  await page.waitForFunction(() => document.querySelector("#demo").contentDocument?.documentElement?.lang === "zh-TW");
  assert.match(await connect.textContent(), /連線/);
  assert.deepEqual(errors, []);
  console.log('Checked homepage and', demos.length, 'demo interfaces');
} finally { await browser.close(); }
