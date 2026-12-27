<script>
  // data is loaded on the server, so the version is already in the first HTML response
  let { data } = $props();
</script>

<h1>notes</h1>
<p>{data.version}</p>
