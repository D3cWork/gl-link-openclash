"""A stand-in for OpenClash's core (Mihomo) in the screen lab: the REST API the OpenClash
extension uses, with a secret, two selector groups and traffic that grows. Not a proxy."""
import json, re, sys, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SECRET = sys.argv[1] if len(sys.argv) > 1 else ""
state = {"mode": "rule", "up": 0, "down": 0, "t": time.time(),
         "groups": {"Proxy": ["🇭🇰 香港 01", "🇯🇵 日本 02", "🇺🇸 US 03", "DIRECT"],
                    "Streaming": ["🇸🇬 Singapore 04", "🇭🇰 香港 01"]},
         "now": {"Proxy": "🇭🇰 香港 01", "Streaming": "🇸🇬 Singapore 04"}}

def proxies():
    out = {"GLOBAL": {"type": "Selector", "all": list(state["groups"]), "now": "Proxy"}}
    for g, nodes in state["groups"].items():
        out[g] = {"type": "Selector", "all": nodes, "now": state["now"][g]}
        for n in nodes:
            out.setdefault(n, {"type": "Vmess", "history": []})
    return {"proxies": out}

class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def reply(self, code, body=None):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(code)
        if data:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers(); self.wfile.write(data)
    def ok(self):
        if SECRET and self.headers.get("Authorization") != f"Bearer {SECRET}":
            self.reply(401, {"message": "Unauthorized"}); return False
        return True
    def body(self):
        n = int(self.headers.get("Content-Length", 0) or 0)
        return json.loads(self.rfile.read(n) or b"{}")
    def do_GET(self):
        if not self.ok(): return
        p = urllib.parse.urlsplit(self.path).path
        if p == "/version": return self.reply(200, {"meta": True, "version": "alpha-lab"})
        if p == "/configs": return self.reply(200, {"mode": state["mode"], "port": 7890})
        if p == "/proxies": return self.reply(200, proxies())
        if p == "/connections":
            dt = time.time() - state["t"]; state["t"] = time.time()
            state["down"] += int(dt * 420_000); state["up"] += int(dt * 38_000)
            return self.reply(200, {"uploadTotal": state["up"], "downloadTotal": state["down"],
                                    "connections": [{}] * 17})
        m = re.match(r"^/proxies/(.+)/delay$", p)
        if m: return self.reply(200, {"delay": 87})
        m = re.match(r"^/group/(.+)/delay$", p)
        if m: return self.reply(200, {n: 90 for n in state["groups"].get(urllib.parse.unquote(m[1]), [])})
        self.reply(404, {"message": "not found"})
    def do_PATCH(self):
        if not self.ok(): return
        if self.path == "/configs":
            state["mode"] = self.body().get("mode", state["mode"]); return self.reply(204)
        self.reply(404, {"message": "not found"})
    def do_PUT(self):
        if not self.ok(): return
        m = re.match(r"^/proxies/(.+)$", self.path)
        g = urllib.parse.unquote(m[1]) if m else None
        name = self.body().get("name")
        if g in state["groups"] and name in state["groups"][g]:
            state["now"][g] = name; return self.reply(204)
        self.reply(400, {"message": "Selector update error: not found"})
    def do_POST(self):
        if not self.ok(): return
        if self.path in ("/cache/fakeip/flush", "/cache/dns/flush"): return self.reply(204)
        self.reply(404, {"message": "not found"})

ThreadingHTTPServer(("127.0.0.1", 9090), H).serve_forever()
