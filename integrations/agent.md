Use JIALAT for bounded tasks. Discover with `jialat tools --index`, then `jialat tools repo.read`. Write a .jlt script ending in `return`. Select only the evidence needed.

```jialat
permissions { repo.read }
return repo.read("build.log").text.matchLines("^ERROR ").count()
```

Ask the host to plan and approve the same invocation. Respect its grants. After a disconnect, check the receipt by request ID. Resume a saved result. Reconcile failed or unknown effects before taking further action. Never mint a new request ID to bypass a reservation.
