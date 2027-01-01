# -*- coding: utf-8 -*-
"""The wgtk mod's parts, each hooking into the client on its own, see `hooks`: our
servers in the login screen's list, see `servers`, its form for them, see `login`, the
windows editing them, see `ui`, our servers' debug drawing in battle, see
`debug_draw`, the free camera of the dead, see `free_camera`, and the friends in a
battle, see `contacts`. The mod itself is `mod_wgtk`, its log lines prefixed
`LOG_PREFIX`."""

from debug_utils import LOG_NOTE, LOG_WARNING


# What the mod's log lines start with, in the client's `game.log`.
LOG_PREFIX = '[wgtk] '


def log(message, *args):
    LOG_NOTE(LOG_PREFIX + message, *args)


def warn(message, *args):
    LOG_WARNING(LOG_PREFIX + message, *args)
