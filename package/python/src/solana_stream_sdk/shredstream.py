"""The messages of Shreds: what you ask for, and what arrives over gRPC.

`SubscribeEntriesRequest` and its filters make a request. The fields are explained in
`crate/solana-stream-sdk/protos/shredstream.proto` of https://github.com/ValidatorsDAO/solana-stream.
"""

from .proto.shredstream_pb2 import *  # noqa: F403
