Use JIALAT for bounded tasks. Discover with `jialat tools --index`, then `jialat tools repo.read`. Write a .jlt script ending in `return`. Select only the evidence needed.

```jialat
permissions { repo.read }
return repo.read("build.log").text.matchLines("^ERROR ").count()
```

Ask the host to approve the plan. Respect its grants. After a disconnect, check the receipt by request ID. Use `workflow resume` for paused steps and `resume` for saved answers. Reconcile failed or unknown effects. Never mint a new request ID to bypass a reservation.
