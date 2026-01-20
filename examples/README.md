# Examples

Example configurations for fly-benchmark-engine.

## nginx

Basic HTTP benchmark using nginx. Great for testing the tool works.

```bash
# Validate configs
fly-bench validate \
  --system examples/nginx/system.yaml \
  --topology examples/nginx/topology.yaml \
  --workload examples/nginx/workload.yaml

# Dry run (no deployment)
fly-bench run \
  --system examples/nginx/system.yaml \
  --topology examples/nginx/topology.yaml \
  --workload examples/nginx/workload.yaml \
  --dry-run

# Full run (requires FLY_API_TOKEN)
export FLY_API_TOKEN=your-token
fly-bench run \
  --system examples/nginx/system.yaml \
  --topology examples/nginx/topology.yaml \
  --workload examples/nginx/workload.yaml \
  --output results.json
```

## Creating Your Own

1. **system.yaml** - Define your Docker image and port
2. **topology.yaml** - Define machine specs and regions
3. **workload.yaml** - Define HTTP operations and rates

See the nginx example for the format.
