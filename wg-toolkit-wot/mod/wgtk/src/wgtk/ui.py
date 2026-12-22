# -*- coding: utf-8 -*-
"""The mod's windows on the login screen, Gameface views of its own, see
`res/gui/gen_resources/wgtk_servers.json`: a button in a corner, which opens the servers'
editor, listing them, to add, change or remove one, each with its address and key, or
to add those published at a link, see `published`.

Each page sizes its window two frames after it is ready, as the game's own pages do, the
client ignoring a size given before, then giving up after 3 s at a default size. Both
windows are made as the login screen shows, hidden: the button shows once sized, and the
editor is shown and hidden as asked, never made again, so that it opens at once: a
window shows itself once ready, ours only when wanted, see [`ModWindow`].

Each view's page reads its model, `window.model`, and calls its commands, which these
views handle: the servers file changes, and the login screen with it.
"""

import GUI
from debug_utils import LOG_CURRENT_EXCEPTION
from frameworks.wulf import Array, ViewModel, ViewSettings, WindowFlags
from gui.impl.gen import R
from gui.impl.pub import ViewImpl
from gui.impl.pub.window_impl import WindowImpl
from gui.Scaleform.daapi.view.login.LoginView import LoginView
from helpers import dependency
from skeletons.account_helpers.settings_core import ISettingsCore

from gui.mods.wgtk import log
from gui.mods.wgtk.servers import read_servers, remove_server, save_server
from gui.mods.wgtk.published import g_publishedFetcher
from gui.mods.wgtk.hooks import ClientHooks


# How far from the screen's bottom right corner the button is, in pixels.
BUTTON_MARGIN = 24


# -- Models --

class ServerModel(ViewModel):
    """A server, as the editor lists it."""

    def __init__(self, properties=4, commands=0):
        super(ServerModel, self).__init__(properties=properties, commands=commands)

    def setShortName(self, value):
        self._setString(0, value)

    def setName(self, value):
        self._setString(1, value)

    def setAddress(self, value):
        self._setString(2, value)

    def setKey(self, value):
        self._setString(3, value)

    def _initialize(self):
        super(ServerModel, self)._initialize()
        self._addStringProperty('shortName', '')
        # Empty where the server gives none, its short name then.
        self._addStringProperty('name', '')
        self._addStringProperty('address', '')
        self._addStringProperty('key', '')


class EditorModel(ViewModel):
    """The editor: the servers, and what its page asks of them, a server by its index
    in the list, a new one below 0, or those published at a link, see `published`."""
    __slots__ = ('onSave', 'onRemove', 'onAddLink', 'onClose', 'onLog')

    def __init__(self, properties=3, commands=5):
        super(EditorModel, self).__init__(properties=properties, commands=commands)

    def getServers(self):
        return self._getArray(0)

    def setStatus(self, value):
        self._setString(1, value)

    def setFetching(self, value):
        self._setBool(2, value)

    def _initialize(self):
        super(EditorModel, self)._initialize()
        self._addArrayProperty('servers', Array())
        # What the last link added gave, for the player, empty before.
        self._addStringProperty('status', '')
        # Whether a link is being fetched.
        self._addBoolProperty('fetching', False)
        # `{index, shortName, name, address, key}`.
        self.onSave = self._addCommand('onSave')
        # `{index}`.
        self.onRemove = self._addCommand('onRemove')
        # `{url}`.
        self.onAddLink = self._addCommand('onAddLink')
        self.onClose = self._addCommand('onClose')
        # `{message}`, of the page, for the client's log.
        self.onLog = self._addCommand('onLog')


class ButtonModel(ViewModel):
    """The button: clicked, and its page sized, for its window to be placed again."""
    __slots__ = ('onClick', 'onSized')

    def __init__(self, properties=0, commands=2):
        super(ButtonModel, self).__init__(properties=properties, commands=commands)

    def _initialize(self):
        super(ButtonModel, self)._initialize()
        self.onClick = self._addCommand('onClick')
        self.onSized = self._addCommand('onSized')


# -- Views --

class EditorView(ViewImpl):
    """The servers' editor, see [`EditorModel`]."""

    def __init__(self):
        settings = ViewSettings(R.mods.wgtk_servers.views.ServersEditor(), model=EditorModel())
        super(EditorView, self).__init__(settings)

    @property
    def viewModel(self):
        return self.getViewModel()

    def _initialize(self, *args, **kwargs):
        super(EditorView, self)._initialize(*args, **kwargs)
        self.viewModel.onSave += self.__onSave
        self.viewModel.onRemove += self.__onRemove
        self.viewModel.onAddLink += self.__onAddLink
        self.viewModel.onClose += self.__onClose
        self.viewModel.onLog += self.__onLog

    def _finalize(self):
        self.viewModel.onSave -= self.__onSave
        self.viewModel.onRemove -= self.__onRemove
        self.viewModel.onAddLink -= self.__onAddLink
        self.viewModel.onClose -= self.__onClose
        self.viewModel.onLog -= self.__onLog
        g_loginWindows.editor = None
        super(EditorView, self)._finalize()

    def _onLoading(self, *args, **kwargs):
        super(EditorView, self)._onLoading(*args, **kwargs)
        self.refresh()

    def refresh(self):
        """Show the servers of the servers file."""
        with self.viewModel.transaction() as model:
            servers = model.getServers()
            servers.clear()
            for server in read_servers():
                item = ServerModel()
                item.setShortName(server.get('short_name') or server.get('name', ''))
                item.setName(server.get('name', '') if 'short_name' in server else '')
                item.setAddress(server.get('address', ''))
                item.setKey(server.get('public_key', ''))
                servers.addViewModel(item)
            servers.invalidate()

    def show_status(self, status, fetching):
        """Show what the link added gives, and whether it is still being fetched."""
        with self.viewModel.transaction() as model:
            model.setStatus(status)
            model.setFetching(fetching)

    def __onSave(self, args):
        try:
            save_server(
                int(args.get('index', -1)),
                args.get('shortName', ''),
                args.get('name', ''),
                args.get('address', ''),
                args.get('key', ''),
            )
            self.refresh()
        except Exception:
            LOG_CURRENT_EXCEPTION()

    def __onRemove(self, args):
        try:
            remove_server(int(args.get('index', -1)))
            self.refresh()
        except Exception:
            LOG_CURRENT_EXCEPTION()

    def __onAddLink(self, args):
        try:
            url = args.get('url', '')
            self.show_status('Fetching %s...' % url.strip(), True)
            g_publishedFetcher.start(url, g_loginWindows.link_added)
        except Exception:
            LOG_CURRENT_EXCEPTION()
            self.show_status('Failed to add the link: see the game\'s log.', False)

    def __onClose(self, *args):
        g_loginWindows.hide_editor()

    def __onLog(self, args):
        log('The editor page said', args.get('message', ''))


class ButtonView(ViewImpl):
    """The button opening the servers' editor."""

    def __init__(self):
        settings = ViewSettings(R.mods.wgtk_servers.views.ServersButton(), model=ButtonModel())
        super(ButtonView, self).__init__(settings)

    @property
    def viewModel(self):
        return self.getViewModel()

    def _initialize(self, *args, **kwargs):
        super(ButtonView, self)._initialize(*args, **kwargs)
        self.viewModel.onClick += self.__onClick
        self.viewModel.onSized += self.__onSized

    def _finalize(self):
        self.viewModel.onClick -= self.__onClick
        self.viewModel.onSized -= self.__onSized
        g_loginWindows.button = None
        super(ButtonView, self)._finalize()

    def __onClick(self, *args):
        g_loginWindows.show_editor()

    def __onSized(self, *args):
        g_loginWindows.place_button()


# -- Windows --

class ModWindow(WindowImpl):
    """A window of the mod, without frame, above the login screen, not holding it,
    hidden until wanted: a window shows itself once ready, ours only if wanted then. It
    is placed once ready and as its size changes, by `place`, a move before being ready
    being lost."""
    __slots__ = ('__wanted', '__focus', '__place')

    def __init__(self, content, place):
        # As the game's own offer banner: its layer the one of its flags.
        super(ModWindow, self).__init__(WindowFlags.WINDOW, content=content, parent=None, areaID=R.areas.default())
        self.__wanted = False
        self.__focus = False
        self.__place = place
        self.onSizeChanged += self.__onSizeChanged

    def want(self, shown, focus=True):
        """Show or hide it, once ready if it isn't yet."""
        self.__wanted = shown
        self.__focus = focus
        if not self.isReady or self.isHidden() != shown:
            return
        if shown:
            self.show(focus)
            self.__place(self)
        else:
            self.hide()

    def _onReady(self):
        if self.__wanted:
            self.show(self.__focus)
        self.__place(self)

    def _finalize(self):
        self.onSizeChanged -= self.__onSizeChanged
        super(ModWindow, self)._finalize()

    def __onSizeChanged(self, *args):
        if self.isReady:
            self.__place(self)


class LoginWindows(object):
    """The mod's windows on the login screen, made as it shows, see the module's
    documentation: the button, shown once ready, and the editor, once asked."""

    def __init__(self):
        self.button = None
        self.editor = None

    def show(self):
        """Make both windows, the button shown once ready, the editor hidden."""
        if self.button is not None:
            return
        try:
            self.button = self.__make(ButtonView(), self.__placeButton)
            self.editor = self.__make(EditorView(), self.__placeEditor)
            self.button.want(True, focus=False)
            log('Made the servers windows')
        except Exception:
            LOG_CURRENT_EXCEPTION()

    def show_editor(self):
        if self.editor is None or not self.editor.isHidden():
            return
        if self.editor.isReady:
            self.editor.content.refresh()
        self.editor.want(True)
        log('Opened the servers editor')

    def link_added(self, message):
        """A link added, see `published`: the editor shows its servers and the message,
        if it is still there."""
        if self.editor is None or not self.editor.isReady:
            return
        self.editor.content.refresh()
        self.editor.content.show_status(message, False)

    def hide_editor(self):
        if self.editor is not None:
            self.editor.want(False)

    def place_button(self):
        """Place the button again, its page sized: the window may not have said its size
        changed, nor be ready yet when it did, see [`ModWindow`]."""
        if self.button is not None and self.button.isReady:
            self.__placeButton(self.button)

    def close(self):
        """Close both, the login screen gone."""
        windows = (self.editor, self.button)
        self.button = None
        self.editor = None
        for window in windows:
            if window is not None:
                try:
                    window.destroy()
                except Exception:
                    LOG_CURRENT_EXCEPTION()

    @staticmethod
    def __make(view, place):
        """A window of the view, hidden until shown, placed by `place`, its page sizing
        it once laid out."""
        window = ModWindow(view, place)
        window.load()
        return window

    @staticmethod
    def __placeButton(window):
        """Place the button in the screen's bottom right corner, `BUTTON_MARGIN` off it.
        A window is placed by its top left corner, in the screen's pixels over the
        interface's scale, as the game places its own: the client's right and bottom
        anchors leave it at the top left."""
        screen_width, screen_height = GUI.screenResolution()[:2]
        scale = dependency.instance(ISettingsCore).interfaceScale.get() or 1
        width, height = window.size
        x = int(screen_width / scale - width - BUTTON_MARGIN)
        y = int(screen_height / scale - height - BUTTON_MARGIN)
        window.move(x, y)

    @staticmethod
    def __placeEditor(window):
        """Place the editor in the screen's middle."""
        window.center()


g_loginWindows = LoginWindows()


# -- Hooks --

HOOKS = ClientHooks('windows')


def install():
    HOOKS.install()


@HOOKS.override(LoginView, '_populate')
def _populate(original, self, *args, **kwargs):
    """The login screen shown: with the mod's windows."""
    result = original(self, *args, **kwargs)
    g_loginWindows.show()
    return result


@HOOKS.override(LoginView, '_dispose')
def _dispose(original, self, *args, **kwargs):
    """The login screen gone: with the mod's windows."""
    try:
        g_loginWindows.close()
    except Exception:
        LOG_CURRENT_EXCEPTION()
    return original(self, *args, **kwargs)
