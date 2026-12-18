"""The executable, corpus and result reader share one checked suite definition."""
from boundary import boundaries
from generate import samples
from links import labels
from priority import priority

NAMES = {'named': 702, 'added': 5, 'tables': 2, 'routes': 4, 'link-owner': 2, 'structural': 32}
GENERATORS = {'cross': samples, 'units': boundaries, 'priority': priority, 'links': labels}
SEEDS = {'cross': 234, 'units': 124, 'priority': 36, 'links': 16, 'bindings': 6,
         'eof-probe': 48, 'commands': 14, 'seams': 32}


def all_groups(baseline):
    return ['links', 'bindings', 'link-owner', 'structural', 'tables', 'routes', 'added', 'syntax-actions',
            *sorted(set(baseline) - {'syntax-actions'}),
            *(key for key in SEEDS if key not in ('links', 'bindings')), 'named']
