"""Standalone compatibility rate limiter for callers with their own work queue."""

from .qps_rate_limiter import QPSRateLimiter

__all__ = ["QPSRateLimiter"]
