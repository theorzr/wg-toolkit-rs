# -*- coding: utf-8 -*-
"""What the client shows of friends besides whether they are online, as its XMPP chat
does, which our servers don't have: the old chat they use only tells that.

Our servers say it by the flags of that same message, of which the client itself makes
nothing:

- `IN_BATTLE_FLAG`: the friend is in a battle. With the tag `PRESENCE_DND`, it has the
  client's busy icon, and its tooltip says so.
- `AWAITED_FLAG`: the friend has yet to accept to be one, or is no longer one. Without
  the tag `SUB_TO`, it has the client's icon of a friend that has to confirm.
- `REQUEST_FLAG`: a player, whose name the message has, asks to be a friend. It has the
  client's own notification, whose buttons add that player as a friend, or remove it,
  which our servers take as accepting and refusing. Its next status ends it.
"""

import time

import BigWorld
from debug_utils import LOG_CURRENT_EXCEPTION
from gui.shared.notifications import NotificationGuiSettings, NotificationPriorityLevel
from messenger import g_settings
from messenger.formatters.users_messages import makeFriendshipRequestText
from messenger.m_constants import PROTO_TYPE, USER_TAG
from messenger.proto.bw.UsersManager import UsersManager
from messenger.proto.xmpp.errors import ClientContactError
from messenger.proto.xmpp.xmpp_constants import CONTACT_ERROR_ID
from notification.actions_handlers import ApproveFriendshipHandler, CancelFriendshipHandler
from notification.decorators import FriendshipRequestDecorator
from notification.listeners import FriendshipRqsListener
from notification.settings import NOTIFICATION_BUTTON_STATE, NOTIFICATION_TYPE, makePathToIcon

from gui.mods.wgtk.hooks import ClientHooks


# The flag of a friend's status for one in a battle, as `contact.rs` of our servers has it.
IN_BATTLE_FLAG = 1
# The flag of one that doesn't have the player as its own friend, from there too.
AWAITED_FLAG = 2
# The flag of a player asking to be a friend, from there too.
REQUEST_FLAG = 4


HOOKS = ClientHooks('contacts')


class FriendRequest(object):
    """A player asking to be a friend, as the client's notification wants a user."""

    def __init__(self, asking_id, name):
        self.asking_id = asking_id
        self.name = name
        self.received_at = time.time()
        # How it ended, a `CONTACT_ERROR_ID`, none until then.
        self.end = None

    def getID(self):
        return self.asking_id

    def getFullName(self):
        return self.name


class FriendRequestDecorator(FriendshipRequestDecorator):
    """The client's notification of a friend request, of a `FriendRequest` instead of an
    XMPP contact: its buttons are there until it ends, then a note says how."""

    def _make(self, entity=None, settings=None):
        if settings:
            self._settings = settings
        self._receivedAt = entity.received_at
        if entity.end is None:
            error = None
            buttons = NOTIFICATION_BUTTON_STATE.VISIBLE | NOTIFICATION_BUTTON_STATE.ENABLED
        else:
            error = ClientContactError(entity.end, entity.name)
            buttons = NOTIFICATION_BUTTON_STATE.HIDDEN
        message = g_settings.msgTemplates.format(
            'friendshipRequest',
            ctx={'text': makeFriendshipRequestText(entity, error)},
            data={
                'timestamp': self._receivedAt,
                'icon': makePathToIcon('friendshipIcon'),
                'buttonsStates': {'submit': buttons, 'cancel': buttons},
            })
        self._vo = {
            'typeID': self.getType(),
            'entityID': self.getID(),
            'message': message,
            'notify': self.isNotify(),
            'auxData': [],
        }


class _Requests(object):
    """The requests not answered yet, and the client's listener showing them."""

    def __init__(self):
        # By account id.
        self.waiting = {}
        # The client's `FriendshipRqsListener`, none out of the garage.
        self.listener = None

    def model(self):
        """The client's notifications, none if it shows none now."""
        return self.listener._model() if self.listener is not None else None

    def add(self, request):
        """A player asks."""
        self.waiting[request.asking_id] = request
        self.show(request)

    def show(self, request):
        """Notify of this request, again if it was."""
        model = self.model()
        if model is not None:
            model.removeNotification(NOTIFICATION_TYPE.FRIENDSHIP_RQ, request.asking_id)
            model.addNotification(FriendRequestDecorator(request))

    def end(self, asking_id, end):
        """The request of this player, if there is one, ended so."""
        request = self.waiting.pop(asking_id, None)
        if request is None:
            return
        request.end = end
        model = self.model()
        if model is not None:
            model.updateNotification(NOTIFICATION_TYPE.FRIENDSHIP_RQ, asking_id, request, False)


REQUESTS = _Requests()


def install():
    """Hook into the client's `UsersManager` and its notifications of friend requests."""
    HOOKS.install()


@HOOKS.override(UsersManager, '_UsersManager__onRosterReceived')
def _on_roster_received(original, self, *args, **kwargs):
    """All the contacts: the requests come again after them, those of another account are
    forgotten."""
    REQUESTS.waiting.clear()
    return original(self, *args, **kwargs)


@HOOKS.override(UsersManager, '_UsersManager__onFriendStatusUpdate')
def _on_friend_status_update(original, self, action, *args, **kwargs):
    """A friend's status: it is tagged first, as the client then shows it again. That of a
    player that isn't a friend is its request."""
    try:
        friend_id = next(iter(action['data']))
        flags = action['flags']
        if flags & REQUEST_FLAG:
            REQUESTS.add(FriendRequest(friend_id, action['originatorNickName']))
            return
        friend = self.usersStorage.getUser(friend_id, PROTO_TYPE.BW)
        is_friend = friend is not None and USER_TAG.FRIEND in friend.getTags()
        if is_friend:
            _tag_friend(friend, flags)
        REQUESTS.end(friend_id, CONTACT_ERROR_ID.FRIENDSHIP_APPROVED if is_friend else CONTACT_ERROR_ID.FRIENDSHIP_CANCELED)
    except Exception:
        LOG_CURRENT_EXCEPTION()
    return original(self, action, *args, **kwargs)


def _tag_friend(friend, flags):
    """Tag this friend as the flags of its status say, or no longer."""
    if flags & IN_BATTLE_FLAG:
        friend.addTags({USER_TAG.PRESENCE_DND})
    else:
        friend.removeTags({USER_TAG.PRESENCE_DND})
    if flags & AWAITED_FLAG:
        friend.removeTags({USER_TAG.SUB_TO})
    else:
        friend.addTags({USER_TAG.SUB_TO})


@HOOKS.override(FriendshipRqsListener, 'start')
def _start_listener(original, self, *args, **kwargs):
    """The client starts showing notifications, in the garage: those of the requests that
    came before are added."""
    result = original(self, *args, **kwargs)
    try:
        REQUESTS.listener = self
        for request in list(REQUESTS.waiting.values()):
            REQUESTS.show(request)
    except Exception:
        LOG_CURRENT_EXCEPTION()
    return result


@HOOKS.override(FriendshipRqsListener, 'stop')
def _stop_listener(original, self, *args, **kwargs):
    """The client stops showing notifications."""
    if REQUESTS.listener is self:
        REQUESTS.listener = None
    return original(self, *args, **kwargs)


@HOOKS.override(ApproveFriendshipHandler, 'handleAction')
def _approve(original, self, model, entityID, *args, **kwargs):
    """The button accepting a request."""
    request = REQUESTS.waiting.get(entityID)
    if request is None:
        return original(self, model, entityID, *args, **kwargs)
    BigWorld.player().addFriend(request.asking_id, request.name)


@HOOKS.override(CancelFriendshipHandler, 'handleAction')
def _cancel(original, self, model, entityID, *args, **kwargs):
    """The button refusing a request."""
    request = REQUESTS.waiting.get(entityID)
    if request is None:
        return original(self, model, entityID, *args, **kwargs)
    BigWorld.player().removeFriend(request.asking_id)
