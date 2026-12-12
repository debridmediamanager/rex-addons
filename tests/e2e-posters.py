#!/usr/bin/env python3
"""Exercise the local management API and read each change back through rex's Plex API."""
import base64
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
from urllib.parse import urlencode
from urllib import request, error

rex = 'http://127.0.0.1:' + os.getenv('REX_PORT', '32981')
host = 'http://127.0.0.1:' + os.getenv('HOST_PORT', '32982')
owner, admin = secrets.token_hex(24), secrets.token_hex(24)
auth = {'Authorization': 'Bearer ' + admin}
plex = {'X-Plex-Token': owner, 'Accept': 'application/json'}


def call(url, headers, body=None, method=None, status=200):
    req = request.Request(url, data=body, headers=headers, method=method)
    try:
        with request.urlopen(req, timeout=30) as resp:
            assert resp.status == status
            return resp.read()
    except error.HTTPError as e:
        assert e.code == status, (url, e.code, e.read()[:300])
        return e.read()


def api(action, status=200, **args):
    return json.loads(call(host + '/api/posters/' + action, auth, json.dumps(args).encode(), status=status))


def manage(path, method='GET', status=200, **args):
    body = json.dumps(args).encode() if args else None
    return json.loads(call(host + '/api/' + path, auth, body, method, status))


def repository(data):
    # A cached checkout lets us install the exact revision under test before it is published.
    folder = data / 'repos/official/addons/posters'
    shutil.copytree(Path(__file__).resolve().parents[1] / 'addons/posters', folder)
    addon = json.loads((folder / 'manifest.json').read_text())
    repo = dict(id='official', name='Official', url='https://example.org/repo',
                commit='fixture', last_fetch=int(time.time()), addons=[dict(addon, dir='addons/posters')])
    (data / 'repos.json').write_text(json.dumps(dict(repos=[repo])))


def install(status=201):
    addon = manage('addons', 'POST', status, repo='official', addon='posters')
    assert addon['provides'] == ['posters'] and addon['enabled'] and not addon['last_sync']


def picture(color):
    return subprocess.check_output(['ffmpeg', '-v', 'error', '-f', 'lavfi', '-i',
                                    'color=' + color + ':s=256x384', '-frames:v', '1',
                                    '-threads', '1', '-f', 'mjpeg', '-'])


def encode(data):
    return base64.b64encode(data).decode()


original, generated, edited = map(picture, ('navy', 'teal', 'gold'))
requests = []


class Images(BaseHTTPRequestHandler):
    def do_POST(self):
        data = self.rfile.read(int(self.headers['content-length']))
        assert owner.encode() not in data and admin.encode() not in data
        assert 'X-Plex-Token' not in self.headers
        requests.append((self.path, data))
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps({'images': [encode(generated)]}).encode())


def start(stack, url, *args, **env):
    p = subprocess.Popen(args, env={**os.environ, **env})
    stack.callback(p.wait)
    stack.callback(p.terminate)
    for _ in range(100):
        assert p.poll() is None
        try:
            return call(url, {})
        except error.URLError:
            time.sleep(.1)
    raise AssertionError('startup timed out')


def run(stack, root):
    server = ThreadingHTTPServer(('127.0.0.1', 0), Images)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.server_close)
    stack.callback(server.shutdown)
    catalog = root / 'catalog.json'
    movie = dict(ratingKey='101', key='/library/metadata/101', type='movie', title='The Coast',
                 year=1928, guid='imdb://tt0000001', librarySectionID=1, rating=8.2,
                 ratingImage='imdb://image.rating', summary='A ship at sea.')
    catalog.write_text(json.dumps(dict(machineIdentifier='poster-test', friendlyName='Poster test',
        sections=[dict(key='1', type='movie', title='Movies', uuid='film'),
                  dict(key='2', type='show', title='TV', uuid='tv')],
        items=[movie, dict(movie, ratingKey='102', key='/library/metadata/102',
                           title='Empty', guid='imdb://tt0000002'),
               dict(ratingKey='103', type='show', title='The Coast', librarySectionID=2,
                    key='/library/metadata/103'),
               dict(ratingKey='104', type='season', title='Season 1', librarySectionID=2,
                    index=1, parentRatingKey='103', key='/library/metadata/104'),
               dict(ratingKey='105', type='episode', title='Pilot', librarySectionID=2,
                    index=1, parentRatingKey='104', grandparentRatingKey='103',
                    key='/library/metadata/105')])))
    start(stack, rex + '/identity', os.environ['REX_BIN'], '--port', rex.split(':')[-1],
          '--catalog', catalog, '--no-state', '--gdm', 'off', '--token', owner,
          REX_DIRECT_URL='off', REX_PLEXTV_URL='http://127.0.0.1:9', REX_TRANSCODER='off',
          REX_ARTWORK_ANALYSIS='off')
    path = rex + '/library/metadata/101'
    call(path + '/posters', plex, original)
    ai = 'http://127.0.0.1:' + str(server.server_port)
    repository(root / 'data')
    start(stack, host + '/', os.environ['REX_ADDONS_BIN'], '--listen', host.split('//')[1],
          '--rex', rex, '--data', root / 'data', REX_POSTERS_TOKEN=owner,
          REX_ADDONS_TOKEN=admin, REX_POSTERS_SD_URL=ai)
    call(host + '/api/posters/browse', {}, b'{}', status=401)
    call(host + '/api/posters/browse', dict(auth, Origin='https://example.org'), b'{}', status=403)
    assert b'Posters' in call(host + '/posters', {})
    api('browse', 404)
    install()
    api('browse', 404, addon='unknown')
    manage('addons/posters/sync', 'POST', 409)
    manage('addons/posters/enabled', 'POST', enabled=False)
    api('browse', 409)
    manage('addons/posters/enabled', 'POST', enabled=True)
    browse = api('browse')
    assert browse['items'][0]['title'] == 'Movies'
    assert len(browse['editor']['styles']) == 23
    assert browse['editor']['defaultStyle'] == 'Cinematic'
    manage('addons/posters/config', 'PUT', style='Anime')
    install(200)
    assert api('browse')['editor']['defaultStyle'] == 'Anime'
    assert len(api('browse', section='1')['items']) == 2
    assert api('browse', show='103')['items'][0]['id'] == '104'
    query = urlencode(dict(type=1, title='Classics', smart=0, sectionId=1,
                           uri='server://poster-test/com.plexapp.plugins.library/library/metadata/101,102'))
    call(rex + '/library/collections?' + query, plex, method='POST')
    collection, = api('browse', section='1', collections=True)['items']
    assert collection['title'] == 'Classics'
    assert len(api('browse', collection=collection['id'])['items']) == 2
    api('item', 400, id='../identity')
    item = api('item', id='101')
    assert item['protected'] and item['original'] == encode(original)
    assert item['rating'] == 8.2 and ['IMDb', 'IMDb 8.2'] in item['overlay']['badges']
    args = dict(id='101', style='ink', variant=0)
    assert api('generate', **args)['image'] == encode(generated)
    assert api('generate', **args)['cached'] and len(requests) == 1
    assert b'The Coast' in requests[0][1] and b'ship' in requests[0][1]
    api('generate', reference=encode(original), **args)
    assert requests[1][0].endswith('img2img')
    restyle = dict(args, restyle=True, reference=encode(original))
    assert not api('generate', **restyle)['cached']
    assert requests[2][0].endswith('img2img')
    edit = json.loads(requests[2][1])
    assert edit['init_images'] == [encode(original)]
    assert 'composition' in edit['prompt'] and 'ink' in edit['prompt']
    assert 0 < edit['denoising_strength'] < json.loads(requests[1][1])['denoising_strength']
    assert api('generate', **restyle)['cached']
    api('generate', 400, restyle=True, **args)
    assert len(requests) == 3
    assert call(path + '/poster', plex) == original
    apply = dict(id='101', expected=item['revision'], base=encode(generated), image=encode(edited),
                 layout={'lettering': True, 'skip': [], 'extra': ['IMAX'], 'bottom': False})
    api('apply', 409, **apply)
    api('apply', replace=True, **apply)
    assert call(path + '/poster', plex) == edited
    api('apply', 409, replace=True, **apply)
    current = api('item', id='101')
    assert current['managed'] and current['base'] == encode(generated)
    assert current['layout'] == apply['layout']
    assert manage('addons/posters', 'DELETE')['removed']
    api('restore', 404, id='101', expected=current['revision'])
    assert call(path + '/poster', plex) == edited
    install()
    assert api('item', id='101')['layout'] == apply['layout']
    # Recover the original even if the host shut down after POST and before the rename.
    record, = (root / 'data/posters').glob('*.json')
    record.rename(record.with_suffix('.pending'))
    assert api('item', id='101')['original'] == encode(original)
    api('restore', id='101', expected=current['revision'])
    assert call(path + '/poster', plex) == original
    empty = api('item', id='102')
    assert not empty['original']
    apply.update(id='102', expected=empty['revision'])
    api('apply', **apply)
    current = api('item', id='102')
    api('restore', id='102', expected=current['revision'])
    assert not api('item', id='102')['original']
    api('apply', **apply)
    call(rex + '/library/metadata/102/posters', plex, original)
    assert api('item', id='102')['protected']
    api('restore', 409, id='102', expected=current['revision'])
    print('PASS management access, browsing, AI/cache, preview, locks, stale edits, apply and restore')


with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
    run(stack, Path(tmp))
