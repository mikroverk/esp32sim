// Run with Playwright installed against a served web/ build.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
const browser = await chromium.launch({ executablePath: process.env.CHROME });
try {
  const page = await browser.newPage();
  await page.goto(new URL('run.html?wasm&fw=atech&lang=zh-TW', process.argv[2]).href);
  await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
  assert.equal(await page.getAttribute('html', 'lang'), 'zh-TW');
  await page.waitForFunction(() => document.querySelector('#status').dataset.state === 'running', null, { timeout:60000 });
  assert.match(await page.innerText('#wbConfigure'), /設定/);
  await page.click('#wbConfigure');
  assert.equal(await page.innerText('#wbConfigDialog h2'), '設定韌體');
  // Display text is not a state signal (including translated text or an error mentioning "running").
  await page.evaluate(() => {
    const status = document.querySelector('#status');
    status.dataset.state = 'idle';
    status.textContent = 'running';
  });
  assert.equal(await page.locator('#wbConfigDialog').evaluate(el => el.open), true);
  await page.evaluate(() => {
    const status = document.querySelector('#status');
    status.textContent = '測試成功';
    status.dataset.state = 'running';
  });
  await page.waitForFunction(() => !document.querySelector('#wbConfigDialog').open);
  await page.click('#wbConfigure');
  await page.keyboard.press('Escape');
  await page.fill('#line', 'clear');
  await page.evaluate(() => { window.originalCanvas = document.querySelector('#tft'); });
  await page.click('#wbLanguage');
  assert.equal(await page.innerText('#clear'), 'clear');
  assert.equal(await page.inputValue('#line'), 'clear');
  assert(await page.evaluate(() => window.originalCanvas === document.querySelector('#tft')));
  await page.click('#wbLanguage');
  await page.click('[data-src="uart0"]');
  assert.equal(await page.innerText('#send'), '傳送到 UART0');
  await page.reload();
  await page.waitForFunction(() => document.documentElement.lang === 'zh-TW');
  assert.equal(await page.innerText('#clear'), '清除');
  await page.waitForFunction(() => document.querySelector('#console').textContent.includes('[Atech]'), null, {timeout: 60000});
} finally { await browser.close(); }
