# -*- coding: utf-8 -*-
"""The mod's hooks into the client: each part of the mod, see `mod_wgtk`, has its
own [`ClientHooks`], installed all or none, so that a part the client no longer fits,
after an update, is left out without the others, and never half installed.

A hook is a function replacing a method, or a property's getter, of a client's class,
called with the client's own first, then as the client calls it. It takes the arguments
it needs and passes on the others as they come, so that the client may add some.
"""

from gui.mods.wgtk import log, warn


class ClientHooks(object):
    """A part's hooks, declared by [`override`], installed by [`install`]."""

    def __init__(self, part):
        self.part = part
        # `(class, name, hook)`.
        self.hooks = []

    def override(self, owner, name):
        """Declare the decorated function the hook of `owner`'s method or property of
        this name."""
        def declare(hook):
            self.hooks.append((owner, name, hook))
            return hook
        return declare

    def install(self):
        """Install every hook, true if done: none if the client misses one of their
        methods."""
        missing = ['%s.%s' % (owner.__name__, name) for owner, name, _ in self.hooks if not hasattr(owner, name)]
        if missing:
            warn('Left out a part the client no longer fits', self.part, missing)
            return False
        for owner, name, hook in self.hooks:
            setattr(owner, name, _hooked(getattr(owner, name), hook))
        log('Installed a part', self.part)
        return True


def _hooked(original, hook):
    """The client's method or property `original`, through `hook`."""
    if isinstance(original, property):
        return property(lambda self: hook(original.fget, self))

    def hooked(*args, **kwargs):
        return hook(original, *args, **kwargs)

    hooked.__name__ = hook.__name__
    return hooked
