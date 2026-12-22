// node docs/demos/record-console.cjs [en|zh]
// Requires jiandu, Python 3, Playwright with Chromium, and ffmpeg.
// Record action frames from the real console. A separate title strip explains each step.
const path = require('node:path');
const { spawn, execFileSync } = require('node:child_process');
const { once } = require('node:events');
const fs = require('node:fs');
const os = require('node:os');
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');

async function record(lang) {
  const zh = lang === 'zh';
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'jiandu-recording-'));
  const output = path.join(__dirname, 'memory-console-' + lang);
  const seed = execFileSync('python3', [path.join(__dirname, 'seed-memory-demo.py'), lang], {
    env: {...process.env, TMPDIR: dir}, encoding: 'utf8'
  });
  const store = JSON.parse(seed.trim().split('\n').at(-1)).demo_data_dir;
  const server = spawn(process.env.JIANDU_BIN || 'jiandu', ['ui', '--data-dir', store, '--port', '0'], {
    stdio: ['ignore', 'pipe', 'pipe'], detached: process.platform !== 'win32'
  });
  let browser;
  try {
    const url = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('Console startup timeout')), 5000);
      const read = (data) => {
        const address = String(data).match(/http:\/\/127\.0\.0\.1:\d+\//);
        if (address) {
          clearTimeout(timer);
          resolve(address[0]);
        }
      };
      server.stderr.on('data', read);
      server.stdout.on('data', read);
    });
    browser = await chromium.launch({executablePath: process.env.CHROMIUM_BIN});
    const width = 928;
    const page = await browser.newPage({viewport: {width, height: 640}});
    const caption = await browser.newPage({viewport: {width, height: 76}});
    let frames = 0;
    let step;
    const text = (en, cn) => zh ? cn : en;
    async function label(index, message) {
      step = index;
      await caption.setContent(`<meta charset="utf-8"><style>
        body{margin:0;background:#174738;color:white;font:600 24px system-ui;
        display:flex;align-items:center;height:100vh;padding:0 28px;gap:22px}
        b{color:#bcdec8;font-size:18px;font-weight:500;letter-spacing:1px}
        span{height:25px;width:1px;background:#72988b}</style>
        <b>JIANDU &nbsp; 0${index} / 04</b><span></span>${message}`);
      await caption.screenshot({path:path.join(dir, `step${index}.png`)});
    }
    async function hold(ticks) {
      const file = path.join(dir, 'frame' + frames + '.png');
      await page.screenshot({path:file});
      for (let i = 0; i < ticks; i++, frames++) {
        if (i) fs.linkSync(file, path.join(dir, 'frame' + frames + '.png'));
        fs.linkSync(path.join(dir, 'step' + step + '.png'), path.join(dir, 'label' + frames + '.png'));
      }
    }
    await page.goto(url);
    await page.locator('[data-scope="project"]').click();
    const title = text('Release window', '发布窗口');
    const item = page.locator('#list').getByText(title, {exact:true});
    await item.waitFor({state: 'attached'});
    await page.mouse.move(810, 290);
    await page.mouse.wheel(0, 128);
    await page.waitForTimeout(240);
    await label(1, text('When can we ship? Check the project notes.', '什么时候能发版？先查看项目记忆。'));
    await hold(16);
    const query = page.locator('#query');
    await query.click();
    await label(2, text('Search the four notes for “release”.', '在四条记忆里搜索「发布」。'));
    for (const ch of text('release','发布')) {
      await page.keyboard.insertText(ch);
      await hold(zh ? 4 : 2);
    }
    await hold(6);
    await page.locator('#search-submit').click();
    await page.locator('#result-count').getByText('1 / 1', {exact:false}).waitFor({timeout:3500});
    await label(3, text('One match. Open “Release window”.', '找到一条匹配记录，打开「发布窗口」。'));
    await item.hover();
    await hold(13);
    await item.click();
    await page.locator('#detail').getByText(title,{exact:true}).waitFor();
    await page.mouse.move(812, 478);
    await hold(6);
    await label(4, text('Fridays only. Run tests and review the changelog.', '只在周五发布。先跑测试，再检查更新日志。'));
    for (let i = 0; i < 11; i++) {
      await page.mouse.wheel(0, 28);
      await page.waitForTimeout(50);
      await hold(1);
    }
    await page.locator('#detail').getByText(zh ? '周五' : 'Fridays').first().waitFor();
    await hold(33);
    await page.screenshot({path:output + '.png'});
    execFileSync('ffmpeg', ['-v','error','-y','-framerate','10','-i',path.join(dir,'label%d.png'),
      '-framerate','10','-i',path.join(dir,'frame%d.png'),'-filter_complex',
      '[0:v][1:v]vstack,split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse=dither=none',
      '-loop','0',output + '.gif']);
  } finally {
    await browser?.close();
    if (server.pid && !server.signalCode && server.exitCode === null) {
      if (process.platform === 'win32') server.kill();
      else process.kill(-server.pid, 'SIGTERM'); // Include the npm launcher's child.
    }
    if (server.exitCode === null && !server.signalCode) await once(server,'exit');
    fs.rmSync(dir,{recursive:true,force:true});
  }
}
(async () => {
  for (const lang of process.argv[2] ? [process.argv[2]] : ['en','zh']) {
    if (!['en','zh'].includes(lang)) throw new Error('Choose en or zh');
    await record(lang);
  }
})().catch(err => { console.error(err); process.exitCode = 1; });
