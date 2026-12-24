# -*- coding: utf-8 -*-
"""Our servers, each with its address and public key, kept in
`res_mods/wgtk/servers.json` in the game's folder, out of the game version's own
`res_mods` folder so that it outlives the game's updates:

    {"servers": [
        {"short_name": "Home", "address": "192.168.1.10:20016", "login": "Player", "password": "secret"},
        {"short_name": "EU1", "name": "Friend EU1", "address": "203.0.113.7:20016", "public_key": "-----BEGIN PUBLIC KEY-----\n...", "url": "https://example.org/wgtk.json"}
    ]}

As the client's own, in `scripts_config.xml`: a server has a short name, and a name, the
login screen's, its short name if none. It has the name last logged into it as, its
`login`, which the login form is filled with, and its `password`, as it is, if the player
had it remembered, see [`ServerList.remember_login`]: the file isn't to be given away
then. A server
added from the HTTPS link its host publishes it at keeps that link, its `url`, see
`published`.

A server's key is written in `res_mods/wgtk/keys`, which the client reads the key of the
server it logs into from, by a resource path out of its resources, `../`, and purged
from the client's cache of its resources. A key is kept in PEM however it was pasted, see
[`pem_key`]. A server without one has none: the client logs into it without encrypting
its login.

The client reads its server list once, `_PreDefinedHostList.readScriptConfig`, from
`scripts_config.xml` and the player's preferences: ours are added after, see
[`ServerList`], and follow the servers file as it changes. They are listed only with
every hook of this part in, see [`install`], the one taking the token above all. Each has a periphery of its
own, so that the lobby's server switch lists it too, see `PERIPHERY_BASE`: switching
logs in again with the last login's name and token, which a server must have sent.

A login to one of our servers is by name and password, never by token, see
[`ServerList.login_params`]: where the login gives none, the name it last logged in as,
switching server from the lobby, else the Game Center's player's. A login is an e-mail,
as the game's servers take: a name, without `@`, is sent as `<name>@wgtk.test`, see
`NAME_DOMAIN`, which tells a server that knows it that the player logs in by name.
"""

import json
import os
import re

import BigWorld
import ResMgr
import WGC
from connection_mgr import CONNECTION_METHOD, ConnectionManager
from debug_utils import LOG_CURRENT_EXCEPTION
from helpers import dependency
from predefined_hosts import HOST_AVAILABILITY, _PreDefinedHostList, g_preDefinedHosts
from skeletons.gui.lobby_context import ILobbyContext
from skeletons.gui.login_manager import ILoginManager

from gui.mods.wgtk import log, warn
from gui.mods.wgtk.hooks import ClientHooks


# The mod's folder, from the game's folder, and as a resource path, the resources
# being the game version's `res_mods` folder; the servers file and the keys in it.
DATA_DIR = 'res_mods/wgtk'
DATA_RES = '../res_mods/wgtk'
# The mod's folder as the `wgtk_servers` mod, which `wgtk` replaced, moved to `DATA_DIR`.
OLD_DATA_DIR = 'res_mods/wgtk_servers'
CONFIG_NAME = 'servers.json'
KEYS_DIR = 'keys'
# How often the servers file is looked at for changes, in seconds.
WATCH_PERIOD = 2.0
# What a key's markers name when it has none, and how long its lines of base64 are, as
# PEM has them.
PEM_LABEL = 'PUBLIC KEY'
PEM_LINE = 64
# The periphery id of our first server, the next ones following: the lobby's server
# switch lists only servers of a periphery, and finds the one to log into by its id. Our
# choice, far past the game's own.
PERIPHERY_BASE = 9000
# The domain of a login that is a name, not an e-mail. Our choice: `.test` is reserved,
# never a real address's, and fits the client's e-mails, of a domain of 2 to 4 letters.
NAME_DOMAIN = 'wgtk.test'


# -- The servers file --

def data_dir():
    """The mod's folder, made if missing, or moved from `OLD_DATA_DIR`: the client runs
    from the game's folder."""
    path = os.path.abspath(DATA_DIR)
    if os.path.isdir(path):
        return path
    old = os.path.abspath(OLD_DATA_DIR)
    if os.path.isdir(old):
        os.rename(old, path)
        log('Moved the mod\'s folder', old, path)
    else:
        os.makedirs(path)
    return path


def config_path():
    return os.path.join(data_dir(), CONFIG_NAME)


def _modified(path):
    """When a file was last changed, none if it is missing."""
    try:
        return os.path.getmtime(path)
    except OSError:
        return None


def read_servers():
    """The servers of the servers file, none if it is missing or broken; an empty one is
    written where it is missing, for the player to fill."""
    path = config_path()
    if not os.path.isfile(path):
        write_servers([])
        return []
    try:
        with open(path) as config:
            servers = json.load(config).get('servers', [])
    except Exception:
        LOG_CURRENT_EXCEPTION()
        return []
    return servers


def write_servers(servers):
    """Write the servers file, then show its servers on the login screen."""
    if dump_servers(servers):
        g_serverList.reload(g_preDefinedHosts)


def dump_servers(servers):
    """Write the servers file, true if written."""
    path = config_path()
    try:
        with open(path, 'w') as config:
            json.dump({'servers': servers}, config, indent=4)
        log('Wrote the servers file', path, len(servers))
        return True
    except Exception:
        LOG_CURRENT_EXCEPTION()
        return False


def save_server(index, short_name, name, address, key):
    """Change the server at this index of the servers file, or add one where there is
    none, of an index below 0; its short name its address if empty, its name and key
    left out if empty, its login and link kept, see [`keep_login`]. Servers are unique by their name, see
    [`server_name`]: a new one replaces the one of its name, and another of its name is
    removed."""
    servers = read_servers()
    server = {
        'short_name': short_name.strip() or address.strip(),
        'address': address.strip(),
    }
    if name.strip():
        server['name'] = name.strip()
    key = pem_key(key)
    if key:
        server['public_key'] = key
    name = server_name(server)
    if not 0 <= index < len(servers):
        index = next((position for position, other in enumerate(servers) if server_name(other) == name), -1)
    if index >= 0:
        if servers[index].get('url'):
            server['url'] = servers[index]['url']
        keep_login(server, servers[index])
        servers[index] = server
    else:
        servers.append(server)
    servers = [other for other in servers if other is server or server_name(other) != name]
    write_servers(servers)


def save_published(url, published):
    """Put the servers published at this link in the servers file, see `published`, in
    place of those it published before and of those of the same name, see
    [`server_name`], where the first of them was, else after the others. Each keeps the
    login of the one it replaces of its name, see [`keep_login`]."""
    servers = read_servers()
    names = set(server_name(server) for server in published)
    replaced = {}
    kept = []
    position = None
    for server in servers:
        name = server_name(server)
        if server.get('url') != url and name not in names:
            kept.append(server)
            continue
        if position is None:
            position = len(kept)
        replaced[name] = server
    if position is None:
        position = len(kept)
    added = []
    for server in published:
        server = dict(server, url=url)
        keep_login(server, replaced.get(server_name(server), {}))
        added.append(server)
    kept[position:position] = added
    write_servers(kept)


def keep_login(server, replaced):
    """Give a server the login of the one it replaces, and its password only if it has the
    same address: another server isn't to be sent it."""
    if replaced.get('login'):
        server['login'] = replaced['login']
        if replaced.get('password') and replaced.get('address') == server['address']:
            server['password'] = replaced['password']


def server_name(server):
    """A server's name, the login screen's, which servers are unique by: its name, else
    its short name, else its address."""
    return (server.get('name') or server.get('short_name') or server.get('address', '')).strip()


def remove_server(index):
    """Remove the server at this index of the servers file."""
    servers = read_servers()
    if 0 <= index < len(servers):
        del servers[index]
        write_servers(servers)


# -- Keys --

def pem_key(text):
    """A public key in PEM, from one pasted however its lines came, lost, doubled or
    flattened to spaces: its base64, between its markers if it has them, in lines of
    `PEM_LINE`, under its markers' label. Empty if it has no base64."""
    label = re.search(r'BEGIN ([A-Z ]*KEY)', text)
    label = label.group(1).strip() if label else PEM_LABEL
    body = re.sub(r'-*\s*(BEGIN|END) [A-Z ]*KEY\s*-*', '', text)
    body = re.sub(r'[^A-Za-z0-9+/=]', '', body)
    if not body:
        return ''
    lines = [body[start:start + PEM_LINE] for start in range(0, len(body), PEM_LINE)]
    return '\n'.join(['-----BEGIN %s-----' % label] + lines + ['-----END %s-----' % label])


def _slug(name):
    return re.sub(r'[^a-z0-9]+', '_', name.lower()).strip('_') or 'server'


def key_path(server):
    """The resource path of a server's key, written in the mod's folder, none if it
    gives none or it can't be written."""
    key = pem_key(server.get('public_key') or '')
    if not key:
        return None
    name = '%s.pubkey' % _slug(server.get('short_name') or server.get('name') or server['address'])
    file_path = os.path.join(data_dir(), KEYS_DIR, name)
    try:
        if not os.path.isdir(os.path.dirname(file_path)):
            os.makedirs(os.path.dirname(file_path))
        with open(file_path, 'w') as key_file:
            key_file.write(key + '\n')
    except Exception:
        LOG_CURRENT_EXCEPTION()
        return None
    # The client caches what res_mods holds as it starts: a key written since is seen
    # once its folder and itself are purged from the cache.
    path = '%s/%s/%s' % (DATA_RES, KEYS_DIR, name)
    ResMgr.purge('%s/%s' % (DATA_RES, KEYS_DIR), True)
    ResMgr.purge(path)
    log('Wrote a server key', file_path, 'seen by the client:', ResMgr.isFile(path))
    return path


# -- The server list --

class ServerList(object):
    """The servers this mod adds to the client's list, after those it had: they are
    taken out and added again as the servers file changes."""

    def __init__(self):
        # How many servers the client listed itself, the first ones.
        self.own = None
        self.modified = None
        # The addresses of ours.
        self.urls = set()

    def ignore_status(self, entry):
        """A server list's entry, `(url, name, [short name,] status, periphery id)`, of
        no status if it is ours: the game's status service knows nothing of them, so
        that theirs would wait for it forever, hiding their ping."""
        if entry[0] not in self.urls:
            return entry
        return entry[:-2] + (HOST_AVAILABILITY.IGNORED, entry[-1])

    def add(self, hosts):
        """Add the servers of the servers file, those of an address already listed left
        out, each of a periphery of its own, see `PERIPHERY_BASE`, so that the lobby can
        switch to it as to the game's own servers."""
        if self.own is None:
            self.own = len(hosts._hosts)
        self.modified = _modified(config_path())
        for position, server in enumerate(read_servers()):
            try:
                address = server['address'].strip()
                short_name = server.get('short_name') or server.get('name') or address
                name = server_name(server)
                periphery_id = PERIPHERY_BASE + position
                if address in hosts._urlMap:
                    warn('Left out a server of an address already listed', name, address)
                    continue
                if periphery_id in hosts._peripheryMap:
                    warn('Left out a server of a periphery already listed', name, periphery_id)
                    continue
                item = hosts._makeHostItem(name, short_name, address, keyPath=key_path(server), peripheryID=periphery_id)
                index = len(hosts._hosts)
                hosts._urlMap[item.url] = index
                hosts._nameMap[item.name] = index
                hosts._peripheryMap[periphery_id] = index
                hosts._hosts.append(item)
                self.urls.add(item.url)
                log('Added a server', short_name, name, address, periphery_id)
            except Exception:
                LOG_CURRENT_EXCEPTION()

    def login_params(self, url, params):
        """A login's parameters, `ConnectionManager.initiateConnection`'s, as sent to the
        server of this address: to ours, by name as an e-mail, see [`login_email`], and
        without its token, which only the game's servers are to see. A login by the Game
        Center's token gives no name: it is the one last logged in as, switching server
        from the lobby, else the Game Center's player's."""
        if url not in self.urls:
            return params
        params = dict(params)
        params.pop('token2', None)
        # By token, the client has the Game Center log in again once refused.
        params['auth_method'] = CONNECTION_METHOD.BASIC
        try:
            params['login'] = login_email(params.get('login') or _last_name() or _wgc_user_name())
        except Exception:
            LOG_CURRENT_EXCEPTION()
        log('Logged into a server by name', url, params.get('login'))
        return params

    def login_name(self, url):
        """The name last logged into the server of this address as, empty if none."""
        return self.server(url).get('login', '')

    def login_password(self, url):
        """The password remembered with the server of this address's [`login_name`], empty if
        none."""
        return self.server(url).get('password', '')

    def server(self, url):
        """The server of this address in the servers file, empty if none."""
        for server in read_servers():
            if server.get('address', '').strip() == url:
                return server
        return {}

    def remember_login(self, url, name, password):
        """Keep the name the server of this address is logged into as, in its `login`, and
        its password, in its `password`, none kept if empty: the servers file is written
        without reloading its servers."""
        servers = read_servers()
        for server in servers:
            if server.get('address', '').strip() != url:
                continue
            if server.get('login') == name and server.get('password', '') == password:
                return
            server['login'] = name
            server.pop('password', None)
            if password:
                server['password'] = password
            if dump_servers(servers):
                self.modified = _modified(config_path())
                log('Remembered a login', url, name, 'with its password' if password else 'without its password')
            return

    def reload(self, hosts):
        """Take out the servers added, add those of the servers file again, and show them
        on the login screen."""
        if self.own is None:
            return
        for url, index in hosts._urlMap.items():
            if index >= self.own:
                del hosts._urlMap[url]
        for name, index in hosts._nameMap.items():
            if index >= self.own:
                del hosts._nameMap[name]
        for periphery_id, index in hosts._peripheryMap.items():
            if index >= self.own:
                del hosts._peripheryMap[periphery_id]
        del hosts._hosts[self.own:]
        self.urls.clear()
        self.add(hosts)
        # The login screen shows the list of the login manager's servers, made again
        # from the client's.
        servers = dependency.instance(ILoginManager).servers
        if servers is None:
            log('Reloaded the servers, without a login screen')
            return
        servers.updateServerList()
        servers.onServersStatusChanged(servers.serverList)
        log('Reloaded the servers', [server['label'] for server in servers.serverList])

    def watch(self):
        """Reload the servers whenever the servers file changes, looked at every
        `WATCH_PERIOD`."""
        try:
            if self.own is not None and _modified(config_path()) != self.modified:
                self.reload(g_preDefinedHosts)
        except Exception:
            LOG_CURRENT_EXCEPTION()
        BigWorld.callback(WATCH_PERIOD, self.watch)


def login_email(login):
    """A login as an e-mail: a name, without `@`, as `<name>@<NAME_DOMAIN>`, an e-mail
    as it is, none as none."""
    if not login or '@' in login:
        return login
    return '%s@%s' % (login, NAME_DOMAIN)


def _last_name():
    """The name the client last logged in as, given by its server, none before."""
    credentials = dependency.instance(ILobbyContext).getCredentials()
    return credentials[0] if credentials else None


def _wgc_user_name():
    """The name of the player the Game Center logged in, empty without it."""
    if not dependency.instance(ILoginManager).wgcAvailable:
        return ''
    try:
        return WGC.getUserName() or ''
    except Exception:
        LOG_CURRENT_EXCEPTION()
        return ''


g_serverList = ServerList()


# -- Hooks --

HOOKS = ClientHooks('servers')


def install():
    """List our servers, if every hook of this part is in: without the one taking the
    token from logins, a login to ours would give the game's token away."""
    if not HOOKS.install():
        return
    if g_preDefinedHosts._isDataLoaded:
        g_serverList.add(g_preDefinedHosts)
    BigWorld.callback(WATCH_PERIOD, g_serverList.watch)
    log('Listed our servers, from the servers file', config_path())


@HOOKS.override(_PreDefinedHostList, 'readScriptConfig')
def _read_script_config(original, self, *args, **kwargs):
    """The client reading its servers: ours are added after."""
    loaded = self._isDataLoaded
    original(self, *args, **kwargs)
    if not loaded and self._isDataLoaded:
        g_serverList.add(self)


@HOOKS.override(_PreDefinedHostList, 'getSimpleHostsList')
def _get_simple_hosts_list(original, self, *args, **kwargs):
    """The client's servers as its lists show them, with their status: ours none, so
    that their ping shows, see [`ServerList.ignore_status`]."""
    entries = original(self, *args, **kwargs)
    try:
        return [g_serverList.ignore_status(entry) for entry in entries]
    except Exception:
        LOG_CURRENT_EXCEPTION()
        return entries


@HOOKS.override(ConnectionManager, 'initiateConnection')
def _initiate_connection(original, self, params, password, url, *args, **kwargs):
    """The client logging into a server: into ours by name, see
    [`ServerList.login_params`], never with the game's token, a failure here failing
    the login."""
    params = g_serverList.login_params(url, params)
    return original(self, params, password, url, *args, **kwargs)
