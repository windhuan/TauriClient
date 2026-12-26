// 手动验证用的测试服务：node test-page/server.mjs [端口]
// 若同目录下有 cert.pem 和 key.pem，则同时在 端口+1 提供自签名 HTTPS。
import { existsSync, readFileSync } from 'node:fs'
import http from 'node:http'
import https from 'node:https'

const port = Number(process.argv[2] ?? 16001)
const file = (name) => new URL(name, import.meta.url)

function handle(req, res) {
  const { pathname } = new URL(req.url, 'http://localhost')
  if (pathname === '/download') {
    res.writeHead(200, { 'Content-Disposition': 'attachment; filename="test.txt"' })
    res.end('download ok')
  } else if (pathname === '/no-cors') {
    // 故意不返回跨域响应头。
    res.end('cross-origin ok')
  } else {
    res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
    res.end(readFileSync(file('index.html')))
  }
}

http.createServer(handle).listen(port, () => console.log(`http://localhost:${port}`))
// 与页面不同源的地址，用于验证跨域请求。
http.createServer(handle).listen(port + 2)
if (existsSync(file('cert.pem'))) {
  const tls = { cert: readFileSync(file('cert.pem')), key: readFileSync(file('key.pem')) }
  https.createServer(tls, handle).listen(port + 1, () => console.log(`https://localhost:${port + 1}`))
}
