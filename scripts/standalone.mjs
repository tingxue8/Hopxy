import { readFile, writeFile } from 'node:fs/promises'

const dist = new URL('../dist/', import.meta.url)
const index = await readFile(new URL('index.html', dist), 'utf8')
const scriptTag = /<script type="module"[^>]* src="([^"]+)"><\/script>/.exec(index)
const stylesheetTag = /<link rel="stylesheet"[^>]* href="([^"]+)">/.exec(index)

if (!scriptTag || !stylesheetTag) {
  throw new Error('The build must contain one JavaScript entry and one stylesheet.')
}

const [javascript, stylesheet] = await Promise.all([scriptTag, stylesheetTag].map(([, path]) =>
  readFile(new URL(path.replace(/^\//, ''), dist), 'utf8'),
))

const html = index
  .replace(scriptTag[0], '')
  .replace(stylesheetTag[0], () => `<style>\n${stylesheet.replaceAll('</style', '<\\/style')}\n</style>`)
  .replace('</body>', () => `<script type="module">\n${javascript.replaceAll('</script', '<\\/script')}\n</script>\n  </body>`)

await writeFile(new URL('hopxy.html', dist), html)
console.log('Standalone prototype written to dist/hopxy.html')
