"""What every process needs that runs scenarios in a network of its own."""

from pathlib import Path

import pytest


def pytest_configure(config: pytest.Config) -> None:
    """The main process chose a folder for temporary files, but in its own /tmp."""
    if config.option.basetemp:
        Path(config.option.basetemp).parent.mkdir(parents=True, exist_ok=True)
