"""Loopback-only HTTPS audio relay fixture. The test supplies a disposable certificate."""
import http.server, ssl
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_GET(self):
        if any(name in self.headers for name in ['Cookie', 'Authorization', 'Referer']) or 'token=' in self.path:
            self.send_error(403)
            return
        if self.path in ('/redirect', '/refuse'):
            self.send_response(302)
            self.send_header('Location', '/radio/master.m3u8' if self.path == '/redirect' else 'https://127.0.0.1/private')
            self.end_headers()
            return
        code, mime = 200, 'application/vnd.apple.mpegurl'
        if self.path == '/radio/master.m3u8':
            data = b'#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000\nlive.m3u8?sig=synthetic\n'
        elif self.path == '/radio/live.m3u8?sig=synthetic':
            data = b'#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\nclip.ts\n'
        elif self.path == '/radio/clip.ts':
            data, mime = b'\x47segment', 'video/mp2t'
        elif self.path == '/media.mp3' and self.headers.get('Range') == 'bytes=3-6':
            data, code, mime = b'abcd', 206, 'audio/mpeg'
        else:
            self.send_error(404)
            return
        self.send_response(code)
        self.send_header('Content-Type', mime)
        self.send_header('Set-Cookie', 'ignored=true')
        self.send_header('Content-Length', str(len(data)))
        if code == 206:
            self.send_header('Content-Range', 'bytes 3-6/100')
            self.send_header('Accept-Ranges', 'bytes')
        self.end_headers()
        self.wfile.write(data)

peer = http.server.HTTPServer(('127.0.0.1',0), Handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain('peer.pem', 'key.pem')
peer.socket = ctx.wrap_socket(peer.socket, server_side=True)
print(peer.server_port, flush=True)
peer.serve_forever()
