"""Pengby SDK: explicit server connections and owned local server helpers."""

from .client import Pengby, AsyncPengby, ChatResult, NEW_FILE_REVISION, attachments
from .server import LocalServer, AsyncLocalServer
from .transport import ApiError, TransportError, RequestOptions, ServerEvent
from .pty import PtyConnection, AsyncPtyConnection, PtyControl
from . import types

__all__ = [
    "Pengby",
    "AsyncPengby",
    "ChatResult",
    "attachments",
    "NEW_FILE_REVISION",
    "LocalServer",
    "AsyncLocalServer",
    "ApiError",
    "TransportError",
    "RequestOptions",
    "ServerEvent",
    "PtyControl",
    "PtyConnection",
    "AsyncPtyConnection",
    "types",
]

from .cloud import PengbyCloud, AsyncPengbyCloud, CloudWorkspace, AsyncCloudWorkspace, CloudChat, AsyncCloudChat
from . import cloud_types
__all__ += ["PengbyCloud", "AsyncPengbyCloud", "CloudWorkspace", "AsyncCloudWorkspace", "CloudChat", "AsyncCloudChat", "cloud_types"]

from .router import PengbyRouter, AsyncPengbyRouter, RouterChatRequest
from .json_socket import JsonSocket, AsyncJsonSocket
__all__ += ["PengbyRouter", "AsyncPengbyRouter", "RouterChatRequest", "JsonSocket", "AsyncJsonSocket"]

# The former names, for code written with them.
Haarness, AsyncHaarness = Pengby, AsyncPengby
HaarnessCloud, AsyncHaarnessCloud = PengbyCloud, AsyncPengbyCloud
HaarnessRouter, AsyncHaarnessRouter = PengbyRouter, AsyncPengbyRouter
__all__ += [
    "Haarness",
    "AsyncHaarness",
    "HaarnessCloud",
    "AsyncHaarnessCloud",
    "HaarnessRouter",
    "AsyncHaarnessRouter",
]
