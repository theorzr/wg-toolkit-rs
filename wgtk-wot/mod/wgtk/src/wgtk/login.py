# -*- coding: utf-8 -*-
"""The login screen's form, for the server it logs into: launched by the Game Center, the
client shows the Game Center's form, logging in as its player by token, which only the
game's servers know. Ours get the normal form instead, of a login and a password, see
[`LoginForms`], its login any name.

The client tells nothing of the server picked in the login screen's list until it logs
in, and the page's properties read from Python don't follow it. Its Flash page calls
`LoginView.startListenCsisUpdate` as the list opens and closes: the form follows the
list's server then, which the page tells as it logs in, made to without logging in, see
[`LoginForms.probe`]; and if it didn't, as the player logs in, see
[`LoginForms.before_login`]. The page's login is kept from logging in by this part's
hook of `LoginView.onLogin`, which is why its hooks are installed all or none.

Launched by the Game Center, the screen starts on the Game Center's form, for a game's
server, even if the client last logged into ours, and doesn't log in by itself, so that
the player picks the server, see [`LoginForms.start`]. Back on the screen after a game,
it stays on the server last logged into.

The normal form is filled, for each of ours, with the name last logged into it as, kept
in the servers file, see [`ServerList.remember_login`]: the client keeps one login,
which logging in by the Game Center clears. It is kept as the player logs in, whether
the server lets them in or not, so that the form is filled again for another try. So is
the password, if the player checks "remember me", which the client hides once launched by
the Game Center: the form shows asterisks for it, as the client's, and logs in with it
unless the player types another, see [`typed_password`].
"""

import BigWorld
from debug_utils import LOG_CURRENT_EXCEPTION
from gui.Scaleform.daapi.view.login.login_modes import base_wgc_mode
from gui.Scaleform.daapi.view.login.login_modes.base_mode import INVALID_FIELDS
from gui.Scaleform.daapi.view.login.login_modes.credentials_mode import CredentialsMode
from gui.Scaleform.daapi.view.login.login_modes.wgc_mode import WgcMode
from gui.Scaleform.daapi.view.login.LoginView import LoginView
from gui.Scaleform.locale.MENU import MENU
from gui.Scaleform.Waiting import Waiting
from helpers.i18n import makeString as _ms

from gui.mods.wgtk import log, warn
from gui.mods.wgtk.hooks import ClientHooks
from gui.mods.wgtk.servers import g_serverList


# `WgcMode`'s private flag: whether it shows the Game Center's form, else its fallback's,
# the normal one.
WGC_FORM_FLAG = '_WgcMode__wgcStoredUserSelected'


class LoginForms(object):
    """Which form the login screen shows: the Game Center's, if the client was launched
    by it, for the game's servers, the normal one for ours. The Game Center's is only
    hidden, so that it shows again for the game's servers, unlike "change account",
    which logs out of the Game Center."""

    def __init__(self):
        # Whether the page is made to log in for its server, see [`probe`], and the
        # server it told; false once the page didn't tell it.
        self.probing = False
        self.probed_url = None
        self.probe_works = True
        # The server of the list last followed, and the one of the form last shown.
        self.followed = None
        self.shown = None

    def start(self, view):
        """The login screen about to show, launched by the Game Center: without the Game
        Center's own login, which logs in as soon as it shows, and, the first time since
        the client started, on a game's server, the one the client last logged into, or
        the list's first if it was ours. Shown again, as the player logs out or is
        disconnected, it stays on the server last logged into, ours included."""
        if _wgc_mode(view) is None:
            return
        first_entry = base_wgc_mode._g_firstEntry
        base_wgc_mode._g_firstEntry = False
        if not first_entry:
            return
        servers = view._servers
        selected = servers.selectedServer
        if selected is None or selected['data'] not in g_serverList.urls:
            return
        for server in servers.serverList:
            if server['data'] not in g_serverList.urls:
                view.loginManager._preferences['server_name'] = server['data']
                servers.updateServerList()
                log('Started on a game\'s server, not ours', server['data'], selected['data'])
                return

    def follow(self, view, shown=False):
        """The login screen shown, if `shown`, or its list closed: its form follows the
        list's server, once the page is done with the change."""
        if shown:
            self.followed = None
        BigWorld.callback(0.0, lambda: self._follow(view))

    def _follow(self, view):
        try:
            url = self.probe(view)
            if url and url != self.followed:
                self.followed = url
                self.show(view, url)
        except Exception:
            LOG_CURRENT_EXCEPTION()

    def probe(self, view):
        """The server of the login screen's list: the page logs into it, at once, its
        form's message cleared after, and is told the login is the probe's, see
        [`probed`]. None if the page didn't tell it, which it then isn't asked again,
        the form following the server only as the player logs in."""
        if not self.probe_works or _wgc_mode(view) is None:
            return None
        self.probing = True
        self.probed_url = None
        try:
            view.as_doAutoLoginS()
        finally:
            self.probing = False
        view.as_setErrorMessageS('', INVALID_FIELDS.ALL_VALID)
        if self.probed_url is None:
            self.probe_works = False
            warn('Stopped probing the login screen\'s server: the page didn\'t tell it')
        return self.probed_url

    def probed(self, url):
        """The page logging into the server of this address: true if it was made to by
        [`probe`], which takes its server instead."""
        if not self.probing:
            return False
        self.probed_url = url
        return True

    def before_login(self, view, url):
        """The player logging into the server of this address: false if the form changes
        to the normal one instead, for the player to fill it, see [`show`]."""
        return self.show(view, url) != 'normal'

    def show(self, view, url):
        """Show the form for the server of this address, if the client was launched by
        the Game Center: 'normal' if it changed to the normal form, 'wgc' if back to the
        Game Center's, none if it stays, filled again if for another of ours. Shown
        again, the Game Center's form takes the focus, as the page gives it to a form it
        shows, else the hidden one keeps it and the screen isn't redrawn."""
        mode = _wgc_mode(view)
        if mode is None:
            return None
        previous = self.shown
        self.shown = url
        wgc = getattr(mode, WGC_FORM_FLAG)
        ours = url in g_serverList.urls
        if ours and (wgc or url != previous):
            mode._fallbackMode.setRememberPassword(bool(g_serverList.login_password(url)))
        if wgc and ours:
            setattr(mode, WGC_FORM_FLAG, False)
            view.update()
            mode._fallbackMode.onPopulate()
            log('Showed the normal login form, for a server of ours', url)
            return 'normal'
        if not wgc and not ours and mode._loginManager.wgcAvailable:
            setattr(mode, WGC_FORM_FLAG, True)
            view.update()
            view.as_enableS(True)
            log('Showed the Game Center\'s login form, for a game\'s server', url)
            return 'wgc'
        if not wgc and ours and url != previous:
            view.update()
            log('Filled the normal login form, for another server of ours', url)
        return None

    def login(self, mode, login):
        """The login the form of the Game Center's mode shows, `login` by the client:
        the normal form's, for ours, the name last logged into it as."""
        if not self.shows_ours(mode):
            return login
        return g_serverList.login_name(self.shown)

    def password(self, mode, password):
        """The password the form of the Game Center's mode shows, `password` by the client:
        for ours, asterisks for the one remembered."""
        if not self.shows_ours(mode):
            return password
        return '*' * len(g_serverList.login_password(self.shown))

    def shows_ours(self, mode):
        """Whether the Game Center's mode shows the normal form, for a server of ours."""
        return not getattr(mode, WGC_FORM_FLAG) and self.shown in g_serverList.urls


def _wgc_mode(view):
    """The login screen's mode if the client was launched by the Game Center, else
    none."""
    mode = getattr(view, '_loginMode', None)
    if isinstance(mode, WgcMode):
        return mode
    return None


def login_to_ours(mode, user_name, password, url):
    """The normal form logging into a server: into ours by any name, false for the
    game's, which the form checks its login for itself. The client's own checks take
    e-mails only."""
    if url not in g_serverList.urls:
        return False
    if Waiting.isVisible():
        return True
    name = user_name.strip()
    if not name:
        message = _ms(MENU.LOGIN_STATUS_EMPTY_LOGIN)
        mode._view.as_setErrorMessageS(message, INVALID_FIELDS.LOGIN_INVALID)
        return True
    password = typed_password(url, name, password)
    if not Waiting.isOpened('login'):
        Waiting.show('login')
    mode._loginManager.initiateLogin(name, password, url, False, mode.rememberUser)
    g_serverList.remember_login(url, name, password if mode.rememberUser else '')
    return True


def typed_password(url, name, password):
    """The password to log into this server of ours with: the form's, or the one remembered
    for this name if the form still shows its asterisks, empty if none is."""
    if password.strip('*'):
        return password
    if name != g_serverList.login_name(url):
        return ''
    return g_serverList.login_password(url)


g_loginForms = LoginForms()


# -- Hooks --

HOOKS = ClientHooks('login form')


def install():
    HOOKS.install()


@HOOKS.override(LoginView, '_populate')
def _populate(original, self, *args, **kwargs):
    """The login screen shown: on the form of its server, see [`LoginForms.start`]."""
    try:
        g_loginForms.start(self)
    except Exception:
        LOG_CURRENT_EXCEPTION()
    result = original(self, *args, **kwargs)
    g_loginForms.follow(self, shown=True)
    return result


@HOOKS.override(LoginView, 'startListenCsisUpdate')
def _start_listen_csis_update(original, self, listening, *args, **kwargs):
    """The login screen's server list opened, or closed: its form follows the list's
    server, see [`LoginForms.follow`]."""
    if not listening:
        g_loginForms.follow(self)
    return original(self, listening, *args, **kwargs)


@HOOKS.override(LoginView, 'onLogin')
def _on_login(original, self, user_name, password, url, *args, **kwargs):
    """The page logging in: unless made to by the mod, see [`LoginForms.probe`], or the
    form changes for the server instead, see [`LoginForms.before_login`]."""
    if g_loginForms.probed(url):
        return None
    try:
        if not g_loginForms.before_login(self, url):
            return None
    except Exception:
        LOG_CURRENT_EXCEPTION()
    return original(self, user_name, password, url, *args, **kwargs)


@HOOKS.override(CredentialsMode, 'doLogin')
def _do_login(original, self, user_name, password, url, *args, **kwargs):
    """The normal form logging in: into ours by any name, see [`login_to_ours`]."""
    try:
        if login_to_ours(self, user_name, password, url):
            return True
    except Exception:
        LOG_CURRENT_EXCEPTION()
    return original(self, user_name, password, url, *args, **kwargs)


@HOOKS.override(WgcMode, 'login')
def _wgc_login(original, self):
    """The login of the Game Center's mode's form: the normal form's, for ours, the name
    last logged into it as, see [`LoginForms.login`]."""
    login = original(self)
    try:
        return g_loginForms.login(self, login)
    except Exception:
        LOG_CURRENT_EXCEPTION()
        return login


@HOOKS.override(WgcMode, 'password')
def _wgc_password(original, self):
    """The password of the Game Center's mode's form: asterisks for the one remembered, for
    ours, see [`LoginForms.password`]."""
    password = original(self)
    try:
        return g_loginForms.password(self, password)
    except Exception:
        LOG_CURRENT_EXCEPTION()
        return password


@HOOKS.override(WgcMode, 'rememberUser')
def _wgc_remember_user(original, self):
    """Whether the Game Center's mode's form has "remember me" checked: as the normal
    form's, for ours."""
    if g_loginForms.shows_ours(self):
        return self._fallbackMode.rememberUser
    return original(self)


@HOOKS.override(WgcMode, 'rememberPassVisible')
def _wgc_remember_visible(original, self):
    """Whether the Game Center's mode's form has "remember me": as the normal form, for
    ours."""
    if g_loginForms.shows_ours(self):
        return self._fallbackMode.rememberPassVisible
    return original(self)


@HOOKS.override(WgcMode, 'setRememberPassword')
def _wgc_set_remember_password(original, self, remember, *args, **kwargs):
    """The player checking "remember me", or not, in the Game Center's mode's form: the
    normal form's, for ours."""
    if g_loginForms.shows_ours(self):
        return self._fallbackMode.setRememberPassword(remember)
    return original(self, remember, *args, **kwargs)
