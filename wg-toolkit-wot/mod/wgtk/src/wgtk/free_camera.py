# -*- coding: utf-8 -*-
"""The free camera of the dead, the client's `FreeVideoCamera`, moved by the keys the
player drives with, wherever they are on the keyboard: forward and backward, and left
and right sideways, as the commands `MOVEMENT` bind them.

The client binds them by its `getVirtualKey`, which turns a command's key into the
character the keyboard's layout prints on it, then reads that character as a key of a
QWERTY keyboard: on an AZERTY one, the key printed Z, bound to moving forward, turns
into Z, read as the key printed W. The keys of the commands are taken as they are,
where the vehicle's own movement reads them.
"""

import CommandMapping
import Math
from AvatarInputHandler.DynamicCameras.free_camera import FreeVideoCamera

from gui.mods.wgtk.hooks import ClientHooks


# The commands moving the camera, and where each moves it, in its frame: x right, z
# ahead.
MOVEMENT = (
    (CommandMapping.CMD_ROTATE_LEFT, (-1, 0, 0)),
    (CommandMapping.CMD_ROTATE_RIGHT, (1, 0, 0)),
    (CommandMapping.CMD_MOVE_FORWARD, (0, 0, 1)),
    (CommandMapping.CMD_MOVE_BACKWARD, (0, 0, -1)),
)


HOOKS = ClientHooks('free camera')


def install():
    """Hook into the client's `FreeVideoCamera`."""
    HOOKS.install()


@HOOKS.override(FreeVideoCamera, '_FreeVideoCamera__onMappingChanged')
def _on_mapping_changed(original, self, *args, **kwargs):
    """Bind the camera's movement to the keys of `MOVEMENT`'s commands, each time the
    camera is enabled and the player binds the commands again."""
    result = original(self, *args, **kwargs)
    self._movementSensor.reloadKeySettings(_movement_mappings())
    return result


def _movement_mappings():
    """Where each key of `MOVEMENT`'s commands moves the camera, by key, as the
    camera's movement sensor takes them."""
    mappings = {}
    for command, direction in MOVEMENT:
        keys = CommandMapping.g_instance.getCommandKeys(command)
        if keys:
            mappings[keys[0]] = Math.Vector3(*direction)
    return mappings
