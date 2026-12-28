"""Loopback-only, in-memory OAuth provider, history, and controlled streaming replies."""

import base64
import hashlib
import http.server
import json
import threading
import time
from urllib.parse import urlsplit, parse_qs, urlencode
from contextlib import contextmanager

port = 39155



def message(key, role, text):
    return dict(id=key, author=dict(role=role), recipient='all', channel='final',
                content=dict(content_type='text', parts=[text]))


def make_thread(key, title):
    return dict(id=key, conversation_id=key, title=title, current_node='root',
                mapping={'root': dict(id='root', parent=None, children=[], message=None)})


def append(chat, item):
    ident = item['id']
    parent = chat['current_node']
    chat['mapping'][ident] = dict(id=ident, parent=parent, children=[], message=item)
    chat['mapping'][parent]['children'].append(ident)
    chat['current_node'] = ident


class Fixture:

    def __init__(self):
        self.events = []
        self.failures = []
        self.release = {}
        self.flow = {}
        self.prompts = []
        self.sentids = set()
        # Prompt, first snapshot and full reply.
        self.cases = {
            'alpha': ('count the birds', 'I counted three birds',
                      'I counted three birds in total. Two were herons and one was a crane.'),
            'spring': ('which trees like water', 'Willows thrive',
                       'Willows thrive in damp soil. Alders also grow well near ponds.'),
        }
        self.chats = {'alpha': make_thread('alpha', 'Meadow survey')}
        a = self.chats['alpha']
        append(a, message('u1', 'user', 'What did the field team see?'))
        append(a, message('p1', 'assistant', 'The team saw two herons by the pond and a crane in the reeds.'))
        a['mapping']['u1']['children'].append('other')
        a['mapping']['other'] = dict(
            id='other', parent='u1', children=[],
            message=message('other', 'assistant', 'Ignored branch'))

    def note(self, name):
        self.events.append(name)
        print(name, flush=True)

    def gate(self, key):
        return self.release.setdefault(key, threading.Event())

    def handle(self, req):
        path = urlsplit(req.path)
        q = parse_qs(path.query)
        auth = req.headers.get('Authorization')
        assert req.client_address[0] == '127.0.0.1' and req.headers['host'] == f'127.0.0.1:{port}'
        assert not req.headers.get('Cookie')

        def response(data):
            payload = json.dumps(data, ensure_ascii=False).encode()
            req.send_response(200)
            req.send_header('Content-Type', 'application/json; charset=utf-8')
            req.send_header('Content-Length', str(len(payload)))
            req.send_header('Connection', 'close')
            req.end_headers()
            req.wfile.write(payload)

        if path.path == '/authorize':
            assert req.command == 'GET' and auth is None
            assert q['client_id'] == ['local-demo'] and q['scope'] == ['conversations']
            assert q['response_type'] == ['code'] and q['code_challenge_method'] == ['S256']
            assert len(q['state']) == 1 and q['state'][0] and ('code_verifier' not in q)
            redirect = q['redirect_uri'][0]
            u = urlsplit(redirect)
            assert u.scheme == 'http' and u.hostname == '127.0.0.1' and (u.port >= 1024) and (u.path == '/callback')
            assert not self.flow
            self.flow.update(challenge=q['code_challenge'][0], redirect=redirect)
            target = redirect + '?' + urlencode({'code': 'fixture-only', 'state': q['state'][0]})
            self.note('authorize')
            req.send_response(302)
            req.send_header('Connection', 'close')
            req.send_header('Content-Length', '0')
            req.send_header('Location', target)
            req.end_headers()
            return

        size = int(req.headers.get('content-length', '0'))
        assert 0 <= size <= 65536
        payload = req.rfile.read(size)
        if path.path == '/token':
            assert req.command == 'POST' and auth is None and self.flow
            form = parse_qs(payload.decode())
            assert form['client_id'] == ['local-demo'] and form['grant_type'] == ['authorization_code']
            assert form['code'] == ['fixture-only']
            assert form['redirect_uri'] == [self.flow['redirect']]
            verifier = form['code_verifier'][0]
            proof = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip('=')
            assert proof == self.flow['challenge'] and 'client_secret' not in form
            self.flow.clear()
            self.note('token')
            response(dict(access_token='fictional-local-only', token_type='Bearer', expires_in=3600))
            return

        assert auth == 'Bearer fictional-local-only'
        if path.path == '/conversations':
            assert req.command == 'GET' and q['order'] == ['updated'] and (q['offset'] == ['0'])
            items = [dict(id=k, title=v['title'], update_time=int(time.time()) - (2 - i) * 3600)
                     for i, (k, v) in enumerate(self.chats.items())]
            self.note('history')
            response(dict(items=list(reversed(items)), total=len(items)))
            return

        if path.path.startswith('/conversation/'):
            key = path.path.split('/')[-1]
            assert req.command == 'GET' and key in self.chats
            self.note('open ' + key)
            response(self.chats[key])
            return
        assert req.command == 'POST' and path.path == '/f/conversation'
        self.stream(req, json.loads(payload))

    def stream(self, req, body):
        assert body['action'] == 'next' and len(body['messages']) == 1
        user = body['messages'][0]
        assert user['author']['role'] == 'user' and user['content']['content_type'] == 'text'
        assert user['id'] not in self.sentids
        self.sentids.add(user['id'])
        key = body.get('conversation_id')
        if key is None:
            key = 'spring'
            assert key not in self.chats and body['parent_message_id']
            self.chats[key] = make_thread(key, 'Waterside trees')
        else:
            assert key == 'alpha' and body['parent_message_id'] == 'p1'
        expected, partial, final = self.cases[key]
        assert user['content']['parts'] == [expected]
        assert key not in self.prompts
        self.prompts.append(key)
        self.note('post ' + key)
        append(self.chats[key], user)
        req.send_response(200)
        req.send_header('Content-Type', 'text/event-stream; charset=utf-8')
        req.send_header('Transfer-Encoding', 'chunked')
        req.send_header('Cache-Control', 'no-store')
        req.send_header('Connection', 'close')
        req.end_headers()

        def event(data):
            raw = ('data: ' + data + '\r\n\r\n').encode()
            for chunk in (raw[:3], raw[3:]):
                req.wfile.write(('%x\r\n' % len(chunk)).encode() + chunk + b'\r\n')
            req.wfile.flush()

        def snapshot(text):
            item = message(key + '-reply', 'assistant', text)
            event(json.dumps(dict(conversation_id=key, message=item)))
            return item

        # The test must copy the partial reply from GTK before releasing this gate.
        snapshot(partial)
        self.note('partial ' + key)
        assert self.gate(key).wait(40)
        item = snapshot(final)
        append(self.chats[key], item)
        event('[DONE]')
        req.wfile.write(b'0\r\n\r\n')
        req.wfile.flush()
        self.note('final ' + key)


@contextmanager
def serve():
    fixture = Fixture()

    class Local(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'

        def log_message(self, *a):
            pass

        def do_GET(self):
            self.close_connection = True
            try:
                fixture.handle(self)
            except Exception as ex:
                tb = ex.__traceback__
                while tb.tb_next:
                    tb = tb.tb_next
                fixture.failures.append((type(ex).__name__, tb.tb_lineno))
                fixture.note('error ' + str(fixture.failures[-1]))
                try:
                    self.send_error(400)
                except OSError:
                    pass

        do_POST = do_GET

    with http.server.ThreadingHTTPServer(('127.0.0.1', port), Local) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield fixture
        finally:
            for gate in fixture.release.values():
                gate.set()
            server.shutdown()
