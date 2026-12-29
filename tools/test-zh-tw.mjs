// Run with Playwright and a served web/ directory. Pass the site root as the first argument.
import assert from 'node:assert/strict';
import { chromium } from 'playwright';
const browser = await chromium.launch({executablePath: process.env.CHROME});
const root = new URL(process.argv[2]);
try {
  const page = await browser.newPage();
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  await page.goto(new URL('index.html?lang=zh-TW', root).href);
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
  await page.goto(new URL('run.html?wasm&fw=c3-hello&lang=zh-TW', root).href);
  await page.waitForSelector('#wbLanguage');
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
  assert.match(await page.innerText('header b'), /藍牙/);
  assert.match(await page.getAttribute('iframe', 'title'), /藍牙/);
  const connect = page.frameLocator("#demo").locator("#connect");
  await page.waitForFunction(() => document.querySelector("#demo").contentDocument?.documentElement?.lang === "zh-TW");
  assert.match(await connect.textContent(), /連線/);
  assert.deepEqual(errors, []);
  console.log('Checked homepage and', demos.length, 'demo interfaces');
} finally { await browser.close(); }
