"""Exercise the browser worker against a loopback-only ChatGPT stand-in."""

import json
import os
import select
import shutil
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from Xlib import X
from Xlib.error import BadDrawable, BadWindow
from reconnect import isolated_screen, process, wait


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path not in ("/", "/c/alpha", "/c/draft"):
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html;charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        if self.server.login:
            self.wfile.write(b'<button data-testid="login-button">Sign in</button>')
            return
        self.wfile.write("""<!doctype html>
        <header></header>
        <aside hidden><nav><a href="/c/alpha">First</a><a href="/c/draft">Second</a></nav></aside>
        <main>
          <div data-message-author-role="assistant">Sample reply</div>
          <form><textarea id="prompt-textarea"></textarea></form>
        </main>
        <script>
        if (location.pathname==='/c/draft') document.querySelector('textarea').value='Keep this';
        const button=document.createElement('button');
        button.textContent=location.pathname==='/'?'Open sidebar':'Otwórz pasek boczny';
        button.onclick=()=>{
          button.remove();
          setTimeout(()=>document.querySelector('aside').hidden=false,480);
        };
        setTimeout(()=>document.querySelector('header').append(button),350);
        </script>""".encode())


def exercise(site, home, screen, env):
    node = Path("/usr/lib/chatgpt/resources/node")
    source = (Path(__file__).resolve().parents[1] / "src/chat_web.cjs").read_text()
    origin = f"http://127.0.0.1:{site.server_port}"
    code = source.replace("https://chatgpt.com", origin)
    assert origin in code and "chatgpt.com" not in code
    env["TMPDIR"] = str(home)
    if "PLAYWRIGHT_BROWSERS_PATH" in os.environ:
        env["PLAYWRIGHT_BROWSERS_PATH"] = os.environ["PLAYWRIGHT_BROWSERS_PATH"]

    def visible():
        count = 0
        for win in screen.screen().root.query_tree().children:
            try:
                if win.get_attributes().map_state == X.IsViewable and win.get_geometry().width > 300:
                    count += 1
            except (BadDrawable, BadWindow):
                pass
        return count

    def ask(action, ok=True, **args):
        print(json.dumps(dict(action=action, **args)), file=child.stdin, flush=True)
        assert select.select([child.stdout], [], [], 90)[0], action
        result = json.loads(child.stdout.readline())
        assert result["ok"] is ok, (action, result)
        return result

    exe = node if node.exists() else shutil.which("node")
    with process([exe, "-e", code], cwd=home, env=env, text=True,
                 stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        assert ask("connect")["canHide"]
        assert [r["name"] for r in ask("list")["rows"]] == ["First", "Second"]
        wait(lambda: visible() == 1, "visible browser")
        assert ask("window", id="", hidden=True)["hidden"]
        wait(lambda: visible() == 0, "hidden browser")
        assert ask("open", id="alpha")["messages"][0]["text"] == "Sample reply"
        assert not ask("window", id="alpha", hidden=False)["hidden"]
        wait(lambda: visible() == 1, "visible again")
        ask("list")
        assert ask("read", id="alpha")["id"] == "alpha"
        ask("open", id="draft")
        assert "draft" in ask("window", False, id="draft", hidden=True)["error"]
        assert visible() == 1
        ask("close")
        ask("connect")
        ask("list")
        site.login = True
        assert ask("window", False, id="", hidden=True)["hidden"] is False
        assert "signing in" in ask("list", False)["error"]
        child.stdin.close()
        assert child.wait(timeout=20) == 0
        wait(lambda: visible() == 0, "closed browser")
        assert not list(home.rglob("codex-native-web-*"))


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without -O so assertions are enabled.")
    with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        site.login = False
        threading.Thread(target=site.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="native-web-", dir="/tmp") as tmp:
                with isolated_screen(Path(tmp)) as (screen, env):
                    exercise(site, Path(tmp), screen, env)
        finally:
            site.shutdown()
    print("PASS automatic sidebar, background sync, draft protection, login fallback and cleanup")
