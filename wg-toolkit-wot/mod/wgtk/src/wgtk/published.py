# -*- coding: utf-8 -*-
"""Servers published at an HTTPS link by their host, added to the servers file from it,
so that a player is given one link rather than an address and a key to copy. The link
serves a server as the servers file has it, see `servers`, or several, in a
`{"servers": [...]}` as the file itself:

    {"short_name": "EU1", "name": "Friend EU1", "address": "203.0.113.7:20016", "public_key": "-----BEGIN PUBLIC KEY-----\n..."}

Only its short name, name, address and key are taken, see `FIELDS`. Each server added
keeps the link it came from, its `url`, and adding the link again replaces the servers
it gave. A server already listed of the same name, the login screen's, is replaced
too, servers being unique by it, see [`servers.save_published`].

A link is fetched only over HTTPS, its certificate checked against the system's own
authorities, and a redirect anywhere but to HTTPS refused: the key is what keeps the
login from being read on the way, and it is worth only as much as the answer giving it.
A link without a scheme is taken as HTTPS.

Fetching runs in a thread of its own, the client's main thread looking at it every
`POLL_PERIOD`, as the client's own RSS downloader does, so that the login screen never
waits for it.
"""

import json
import ssl
import threading
import urllib2
import urlparse

import BigWorld
from debug_utils import LOG_CURRENT_EXCEPTION

from gui.mods.wgtk import log, warn
from gui.mods.wgtk.servers import save_published


# How long a link has to answer, in seconds. Our choice.
TIMEOUT = 10.0
# How often the main thread looks at a fetch, in seconds. Our choice.
POLL_PERIOD = 0.1
# The most bytes a link may serve, a servers file being a few kilobytes. Our choice.
MOST_BYTES = 64 * 1024
# The fields of a published server that are taken, all strings.
FIELDS = ('short_name', 'name', 'address', 'public_key')
# Who the fetch says it is: some hosts refuse urllib's own name. Our choice.
USER_AGENT = 'wgtk-mod'


class PublishedFetcher(object):
    """The one link fetched at a time, its end told to `on_done` with a message for the
    player."""

    def __init__(self):
        # The fetch running, none between them.
        self.fetch = None
        # What is told the fetch's end.
        self.on_done = None

    @property
    def fetching(self):
        return self.fetch is not None

    def start(self, url, on_done):
        """Fetch the servers at this link, see the module's documentation, then add them
        to the servers file; the message for the player is given to `on_done` once done,
        or at once if it can't be fetched. None is fetched while another is."""
        if self.fetch is not None:
            return
        https = https_url(url)
        if https is None:
            on_done('Only HTTPS links: the key of a server given over HTTP can\'t be trusted.')
            return
        self.fetch = PublishedFetch(https)
        self.on_done = on_done
        self.fetch.start()
        log('Started fetching a server link', https)
        BigWorld.callback(POLL_PERIOD, self.poll)

    def poll(self):
        """Look at the fetch, again later until it is done."""
        if self.fetch.is_alive():
            BigWorld.callback(POLL_PERIOD, self.poll)
            return
        fetch = self.fetch
        on_done = self.on_done
        self.fetch = None
        self.on_done = None
        on_done(self.done_message(fetch))

    def done_message(self, fetch):
        """Add the servers fetched, the message for the player saying which, or why
        none."""
        if fetch.error is not None:
            warn('Failed to fetch a server link', fetch.url, fetch.error)
            return 'Failed to add the link: %s.' % fetch.error
        try:
            save_published(fetch.url, fetch.servers)
        except Exception:
            LOG_CURRENT_EXCEPTION()
            return 'Failed to add the link: the servers file couldn\'t be written.'
        names = [server.get('name') or server['short_name'] for server in fetch.servers]
        log('Added the servers of a link', fetch.url, names)
        return 'Added: %s.' % ', '.join(names)


def https_url(url):
    """A link as fetched, HTTPS if it gives no scheme, none if it gives another or no
    host."""
    url = url.strip()
    if '://' not in url:
        url = 'https://' + url
    parts = urlparse.urlsplit(url)
    if parts.scheme.lower() != 'https' or not parts.hostname:
        return None
    return url


class PublishedFetch(threading.Thread):
    """A link being fetched, in a thread of its own: its servers once done, or why it
    failed."""

    def __init__(self, url):
        super(PublishedFetch, self).__init__(name='wgtk-published')
        self.daemon = True
        # The link, HTTPS.
        self.url = url
        # The servers published, once fetched.
        self.servers = None
        # Why the fetch failed, for the player, once it did.
        self.error = None

    def run(self):
        try:
            self.servers = published_servers(fetch_https(self.url))
        except Exception as error:
            self.error = error_text(error)


def fetch_https(url):
    """The document at an HTTPS link, its certificate and host name checked, see the
    module's documentation."""
    # A context of our own: the client's default one may be set not to check.
    context = ssl.create_default_context()
    opener = urllib2.build_opener(urllib2.HTTPSHandler(context=context), HttpsRedirectHandler())
    request = urllib2.Request(url, headers={'User-Agent': USER_AGENT, 'Accept': 'application/json'})
    response = opener.open(request, timeout=TIMEOUT)
    try:
        if urlparse.urlsplit(response.geturl()).scheme.lower() != 'https':
            raise ValueError('it was answered out of HTTPS')
        body = response.read(MOST_BYTES + 1)
    finally:
        response.close()
    if len(body) > MOST_BYTES:
        raise ValueError('it serves more than %d KiB' % (MOST_BYTES // 1024))
    return body


class HttpsRedirectHandler(urllib2.HTTPRedirectHandler):
    """Redirects followed only to HTTPS: one to HTTP would serve the key unchecked."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if urlparse.urlsplit(newurl).scheme.lower() != 'https':
            raise ValueError('it redirects out of HTTPS, to %s' % newurl)
        return urllib2.HTTPRedirectHandler.redirect_request(self, req, fp, code, msg, headers, newurl)


def published_servers(body):
    """The servers a link serves, as the servers file keeps them, see the module's
    documentation: their known fields only, a short name their address if none."""
    try:
        document = json.loads(body)
    except ValueError:
        raise ValueError('it doesn\'t serve JSON')
    if isinstance(document, dict) and 'servers' in document:
        entries = document['servers']
    else:
        entries = [document]
    if not isinstance(entries, list) or not entries:
        raise ValueError('it serves no server')
    servers = []
    for entry in entries:
        if not isinstance(entry, dict):
            raise ValueError('it serves a server that isn\'t an object')
        server = {}
        for field in FIELDS:
            value = entry.get(field)
            if isinstance(value, basestring) and value.strip():
                server[field] = value.strip()
        if 'address' not in server:
            raise ValueError('it serves a server without an address')
        server.setdefault('short_name', server['address'])
        servers.append(server)
    return servers


def error_text(error):
    """Why a fetch failed, for the player."""
    if isinstance(error, urllib2.HTTPError):
        return 'it answered %d %s' % (error.code, error.msg)
    if isinstance(error, urllib2.URLError):
        error = error.reason
    if isinstance(error, ssl.CertificateError):
        return 'its certificate is for another host (%s)' % error
    if isinstance(error, ssl.SSLError) and 'CERTIFICATE_VERIFY_FAILED' in str(error):
        return 'its certificate isn\'t trusted'
    try:
        return str(error) or error.__class__.__name__
    except UnicodeError:
        return error.__class__.__name__


g_publishedFetcher = PublishedFetcher()
