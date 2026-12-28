"""Loopback-only OAuth and Responses fixture with a disposable signing key."""
import http.server, threading, hashlib, base64, json, time
from urllib.parse import urlsplit, parse_qs, urlencode
from contextlib import contextmanager
from cryptography.hazmat.primitives.asymmetric import padding, rsa
from cryptography.hazmat.primitives import hashes
port = 39155
origin = 'http://127.0.0.1:39155'
resource = origin + '/v1'
client = 'issued_fixture_1'

def b(data):
    return base64.urlsafe_b64encode(data).rstrip(b'=').decode()

def enc(data):
    return b(json.dumps(data).encode())

class Fixture:

    def __init__(self):
        self.scenario = 'plan'
        self.events = []
        self.failures = []
        self.release = {}
        self.key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        self.history = []
        self.with_files = False
        self.custom_model = False
        self.profile = False
        self.tail = ' on the riverbank.\nŻółte liście 🍂'
        self.files = {
            'trees.pdf': b'%PDF-1.6 synthetic',
            'leaves.png': base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAIklEQVR4nGNkaGAgCTCRppxhVANRgIk4ZQgwqoEYQHIoAQC7HwCg8pZY7gAAAABJRU5ErkJggg=='),
            'notes.txt': b'Synthetic notes',
        }
        self.cases = {'spring': ('which trees like water', 'Willows thrive', 'Willows thrive in damp soil. Alders also grow well near ponds.'), 'alpha': ('and birds', 'Look for herons', 'Look for herons on the bank.')}

    def gate(self, key):
        return self.release.setdefault(key, threading.Event())

    def note(self, name):
        print(name, flush=True)
        self.events.append(name)

    def handle(self, req):
        path = urlsplit(req.path)

        def reply(v):
            data = json.dumps(v).encode()
            req.send_response(200)
            req.send_header('Content-Type', 'application/json')
            req.send_header('Content-Length', str(len(data)))
            req.end_headers()
            req.wfile.write(data)
        if path.path == '/api/accounts/authorize':
            query = {k: v[0] for k, v in parse_qs(path.query).items()}
            assert query['resource'] == resource and query['response_type'] == 'code'
            assert query['code_challenge_method'] == 'S256' and len(query['state']) >= 20 and (len(query['nonce']) >= 20)
            assert 'chatgpt.tokens.use.direct' in query['scope'].split()
            assert query['ext_agent_host_id'].startswith('urn:uuid:')
            first = 'authorize' not in self.events
            if first:
                assert query['client_id'] == 'dynamic_agent_client' and query['agent_name_hint'] == 'Codex Native'
            else:
                assert query['client_id'] == client and 'agent_name_hint' not in query and (self.q['ext_agent_host_id'] == query['ext_agent_host_id'])
            self.q = query
            back = {'code': 'fixture-code', 'state': query['state']}
            if first:
                back['client_id'] = client
            self.note('authorize')
            req.send_response(302)
            req.send_header('Location', query['redirect_uri'] + '?' + urlencode(back))
            req.end_headers()
            return
        if path.path == '/.well-known/jwks.json':
            self.note('keys')
            n = self.key.public_key().public_numbers().n
            return reply(dict(keys=[dict(kid='test', kty='RSA', n=b(n.to_bytes(256, 'big')), e='AQAB')]))
        body = req.rfile.read(int(req.headers.get('Content-Length', '0')))
        if path.path.startswith('/api/accounts/oauth/'):
            form = {k: v[0] for k, v in parse_qs(body.decode()).items()}
            assert form['client_id'] == client and 'client_secret' not in form
            if path.path.endswith('revoke'):
                assert form['token'] == ('rotated' if self.scenario in ('keyring', 'key-auto') else 'replacement') and form['token_type_hint'] == 'refresh_token'
                self.note('revoked')
                req.send_response(200)
                req.end_headers()
                return
            assert path.path.endswith('token') and form['resource'] == resource
            if form['grant_type'] == 'refresh_token':
                if self.scenario in ('keyring', 'key-auto', 'key-expiry'):
                    assert form['refresh_token'] == 'replacement'
                    if self.scenario == 'key-expiry' or (self.scenario == 'keyring' and "outage" not in self.events):
                        expired = self.scenario == 'key-expiry'
                        self.note('expired' if expired else 'outage')
                        req.send_response(400 if expired else 503)
                        req.send_header("Content-Type", "application/json")
                        req.send_header("Connection", "close")
                        req.end_headers()
                        req.wfile.write(b'{"error":"invalid_grant"}' if expired else b'{}')
                        return
                    self.note('refresh')
                    return reply(dict(access_token='renewed', token_type='Bearer', expires_in=3600, refresh_token='rotated'))
                assert form['refresh_token'] == 'test-renew'
                self.note('refresh')
                return reply(dict(access_token='renewed', token_type='Bearer', expires_in=3600, refresh_token='replacement'))
            assert form['redirect_uri'] == self.q['redirect_uri'] and form['code'] == 'fixture-code'
            assert b(hashlib.sha256(form['code_verifier'].encode()).digest()) == self.q['code_challenge']
            claims = dict(sub='synthetic-person', aud=client, iss=origin, nonce=self.q['nonce'], exp=int(time.time()) + 600)
            if self.scenario == 'nonce':
                claims['nonce'] = 'different'
            if self.scenario == 'audience':
                claims['aud'] = 'wrong-client'
            if self.scenario == 'expired':
                claims['exp'] = 1
            if self.scenario == 'issuer':
                claims['iss'] = 'https://example.invalid'
            if self.scenario == 'permission':
                self.q['scope'] = 'openid'
            signed = enc(dict(kid='test', alg='RS256')) + '.' + enc(claims)
            jwt = signed + '.' + b(self.key.sign(signed.encode(), padding.PKCS1v15(), hashes.SHA256()))
            if self.scenario == 'signature':
                self.key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
            self.note('token')
            return reply(dict(access_token='short', id_token=jwt, scope=self.q['scope'], expires_in=2, refresh_token='test-renew', token_type='Bearer'))
        assert self.scenario in ('plan', 'stop-plan', 'drop-plan', 'active-plan', 'idle-plan', 'save-plan', 'files-plan', 'model-plan', 'profile-plan', 'resume-plan', 'key-first', 'keyring', 'key-auto')
        assert req.headers['Authorization'] == 'Bearer renewed'
        if path.path == '/v1/models':
            self.note('models')
            return reply(dict(models=[
                dict(visibility='hide', slug='hidden', display_name='Hidden'),
                dict(visibility='list', slug='test', display_name='Demo'),
                dict(visibility='list', slug='fast', display_name='Fast',
                     default_reasoning_level='low', supported_reasoning_levels=[
                         dict(effort='low', description='Quick answers for simple tasks.'),
                         dict(effort='high', description='More time for complex reasoning and analysis.'),
                     ]),
            ]))
        assert path.path == '/v1/responses'
        data = json.loads(body)
        assert data['store'] is False and data['stream'] is True
        if self.custom_model:
            assert data['model'] == 'fast' and data['reasoning'] == {'effort': 'high'}
        else:
            assert data['model'] == 'test' and 'reasoning' not in data
        if self.profile:
            if self.history:
                assert 'instructions' not in data
            else:
                assert data['instructions'] == 'keep it simple'
                context = data['input'].pop(0)
                assert context['role'] == 'user' and context['content'].endswith('i like owls')
        else:
            assert data['instructions'].startswith('Be a helpful general-purpose')
        name = 'alpha' if self.history else 'spring'
        prompt, partial, final = self.cases[name]
        self.history.append(dict(role='user', content=prompt))
        if self.scenario == 'files-plan':
            self.with_files = True
            pdf, png, text = self.files.values()
            parts = [
                dict(type='input_text', text=prompt),
                dict(type='input_file', filename='trees.pdf',
                     file_data='data:application/pdf;base64,' + base64.b64encode(pdf).decode()),
                dict(type='input_image', image_url='data:image/png;base64,' + base64.b64encode(png).decode()),
                dict(type='input_text', text='Attached file notes.txt\n' + text.decode()),
            ]
            assert data['input'] == [dict(role='user', content=parts)]
        else:
            # Even after reopening a saved chat only the original prompt text returns.
            assert data['input'] == self.history
        req.send_response(200)
        req.send_header('Content-Type', 'text/event-stream')
        req.send_header('Connection', 'close')
        req.end_headers()

        def event(**e):
            req.wfile.write(('data: ' + json.dumps(e) + '\n\n').encode())
            req.wfile.flush()
        event(type='response.output_text.delta', delta=partial)
        self.note('partial ' + name)
        assert self.gate(name).wait(35)
        if self.scenario == 'drop-plan' and 'interrupted' not in self.events:
            for char in self.tail:
                event(type='response.output_text.delta', delta=char)
            self.history.clear()
            self.note('interrupted')
            return  # Close the connection without a terminal event.
        if self.scenario == 'idle-plan':
            time.sleep(124)
            self.note('idle')
            self.gate('keep-open').wait(25)
            return
        if self.scenario == 'active-plan':
            for _ in range(5):
                time.sleep(25)
                char = final[len(partial)]
                partial += char
                event(type='response.output_text.delta', delta=char)
        event(type='response.output_text.delta', delta=final[len(partial):])
        event(type='response.completed', response={'status': 'completed'})
        self.history.append(dict(role='assistant', content=final))
        self.note('final ' + name)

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
            except BaseException as ex:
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
            server.shutdown()
