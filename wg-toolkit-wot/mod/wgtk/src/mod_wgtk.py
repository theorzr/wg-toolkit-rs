# -*- coding: utf-8 -*-
"""wg-toolkit for the client, for the servers of `wg-toolkit-wot`: our servers in the
login screen's server list, each with its address and public key, logged into by name,
see `wgtk.servers`, through the normal login form where the Game Center's shows, filled
with the name last logged into each as, see `wgtk.login`, a button on the login screen
opening their editor, see `wgtk.ui`, our servers' debug drawing in battle, whole and
easier to read, see `wgtk.debug_draw`, and the free camera of the dead moved by the keys
the player drives with, whatever the keyboard's layout, see `wgtk.free_camera`.

The client loads this script at its start, before the login screen: each part hooks into
the client there, its hooks installed all or none, see `wgtk.hooks`.
"""

from gui.mods.wgtk import debug_draw, free_camera, login, servers, ui, wheels_probe


servers.install()
login.install()
ui.install()
debug_draw.install()
free_camera.install()
# TEMPORARY: the probe of others' wheels, see `wgtk.wheels_probe`.
wheels_probe.install()


def init():
    pass


def fini():
    pass
