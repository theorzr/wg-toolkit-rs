# -*- coding: utf-8 -*-
"""TEMPORARY probe of the general wheels of the vehicles of others, which stop rolling
once spotted again: once a second, for each, in `game.log`, how many `wheelsScroll`
updates came, the vehicle's own wheel filters' output, what the appearance's filter
retrievers read, which its wheels animator is linked to, and the speeds that animator
turns its wheels at. To be removed once the bug is found.
"""

import BigWorld
import CGF
import NetworkFilters
from debug_utils import LOG_CURRENT_EXCEPTION
from Vehicle import Vehicle

from gui.mods.wgtk.hooks import ClientHooks
from gui.mods.wgtk import log


# How often the wheels are logged, in seconds.
PERIOD = 1.0

HOOKS = ClientHooks('wheels probe')

# The `wheelsScroll` updates each vehicle got since last logged, by id.
_updates = {}


def install():
    if HOOKS.install():
        BigWorld.callback(PERIOD, _tick)


@HOOKS.override(Vehicle, 'set_wheelsScroll')
def _set_wheels_scroll(original, self, *args, **kwargs):
    _updates[self.id] = _updates.get(self.id, 0) + 1
    return original(self, *args, **kwargs)


@HOOKS.override(Vehicle, 'startVisual')
def _start_visual(original, self, *args, **kwargs):
    result = original(self, *args, **kwargs)
    log('Wheels probe: started visual', self.id, _filter_ids(self))
    return result


@HOOKS.override(Vehicle, 'onLeaveWorld')
def _on_leave_world(original, self, *args, **kwargs):
    log('Wheels probe: left world', self.id, _filter_ids(self))
    return original(self, *args, **kwargs)


def _tick():
    try:
        player = BigWorld.player()
        own = getattr(player, 'playerVehicleID', None)
        for entity in BigWorld.entities.values():
            if isinstance(entity, Vehicle) and entity.id != own and entity.wheelsScrollFilters:
                _log_vehicle(entity)
    except Exception:
        LOG_CURRENT_EXCEPTION()
    BigWorld.callback(PERIOD, _tick)


def _log_vehicle(vehicle):
    """One line of a vehicle's wheels, see the module's documentation."""
    updates = _updates.pop(vehicle.id, 0)
    smoothed = _rounded(vehicle.wheelsScrollSmoothed or [])
    appearance = vehicle.appearance
    retrieved = _retrieved(appearance) if appearance is not None else None
    speeds = None
    if appearance is not None and appearance.wheelsAnimator is not None:
        try:
            speeds = _rounded(appearance.wheelsAnimator.getWheelsSpeed())
        except Exception:
            speeds = 'error'
    log(
        'Wheels probe',
        vehicle.id,
        'started=%s' % vehicle.isStarted,
        'updates=%d' % updates,
        'packed=%s' % (list(vehicle.wheelsScroll)[:4],),
        'filters=%s' % (smoothed[:4],),
        'retrievers=%s' % (retrieved,),
        'animator=%s' % (speeds[:4] if isinstance(speeds, list) else speeds,),
        'filter_ids=%s' % (_filter_ids(vehicle),),
    )


def _retrieved(appearance):
    """What the appearance's filter retrievers read, and the ids of their filters if
    they tell them."""
    try:
        go = getattr(appearance, '_CommonTankAppearance__filterRetrieversGo', None)
        if go is None:
            return 'no retrievers'
        hierarchy = CGF.findHierarchySingleton(appearance._spaceID)
        values = []
        for child in hierarchy.getDirectChildren(go)[:4]:
            retriever = child.findWrite(NetworkFilters.FloatFilterRetriever)
            values.append(round(retriever.value, 2) if retriever is not None else None)
        return values
    except Exception as e:
        return 'error %r' % (e,)


def _filter_ids(vehicle):
    """The ids of the vehicle's first two wheel scroll filters, to tell new ones."""
    filters = vehicle.wheelsScrollFilters or []
    return [id(f) % 100000 for f in filters[:2]]


def _rounded(values):
    return [round(value, 2) for value in values]
