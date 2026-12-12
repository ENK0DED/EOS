"""REST golden cases: what the Python server of EOS answers to sequences of HTTP requests.

The recorder (``parity.rest.record``) runs the FastAPI app of ``akkudoktoreos.server.eos``
in the recording process, one fresh server per case, and writes the exchanges below
``parity/rest/golden``. The replay client (``parity.rest.replay``) sends them to a running
server and reports every difference. ``parity/README.md`` describes the format and the
set-up contract a server under test must offer.
"""
