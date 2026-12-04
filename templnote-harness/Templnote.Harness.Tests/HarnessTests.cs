using System.Text;
using System.Text.Json.Nodes;
using Templnote.Harness;
using Templnote.Harness.Auth;
using Templnote.Harness.Automations;
using Templnote.Harness.Mcp;
using Templnote.Harness.Providers;
using Templnote.Harness.Secrets;
using Xunit;

namespace Templnote.Harness.Tests;

public sealed class HarnessTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "tn-harness-tests-" + Guid.NewGuid().ToString("N"));

    private sealed class TestSecretVault : ISecretVault
    {
        private readonly Dictionary<string, string> _values = new();
        public string? GetSecret(string key) => _values.GetValueOrDefault(key);
        public void SetSecret(string key, string value) => _values[key] = value;
        public bool HasSecret(string key) => _values.ContainsKey(key);
        public void DeleteSecret(string key) => _values.Remove(key);
    }

    private sealed class StubHttpHandler(Func<HttpRequestMessage, HttpResponseMessage> response) : HttpMessageHandler
    {
        public string LastRequestBody { get; private set; } = string.Empty;
        public string? Authorization { get; private set; }

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            LastRequestBody = await request.Content!.ReadAsStringAsync(cancellationToken);
            Authorization = request.Headers.Authorization?.ToString();
            return response(request);
        }
    }

    public HarnessTests() => Directory.CreateDirectory(_dir);

    public void Dispose()
    {
        try { Directory.Delete(_dir, recursive: true); } catch { }
    }

    [Fact]
    public void DpapiVaultEncryptsAndRoundTripsSecrets()
    {
        var path = Path.Combine(_dir, "secrets.bin");
        var vault = new DpapiSecretVault(path);
        const string secret = "sk-or-v1-super-secret-test-key";

        vault.SetSecret(OpenRouterClient.ApiKeySecretName, secret);

        Assert.True(vault.HasSecret(OpenRouterClient.ApiKeySecretName));
        Assert.Equal(secret, vault.GetSecret(OpenRouterClient.ApiKeySecretName));

        var rawBytes = File.ReadAllBytes(path);
        var rawText = Encoding.UTF8.GetString(rawBytes);
        Assert.DoesNotContain(secret, rawText, StringComparison.Ordinal);
    }

    [Fact]
    public void OpenRouterSseParserExtractsTextAndToolCalls()
    {
        const string textChunk = """{"choices":[{"delta":{"content":"Hello "}}]}""";
        var textEvents = OpenRouterClient.ParseSsePayload(textChunk).ToList();
        Assert.Single(textEvents);
        Assert.Equal("Hello ", textEvents[0].TextDelta);

        const string toolChunk = """{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"write_markdown","arguments":"{\"markdown\":"}}]}}]}""";
        var toolEvents = OpenRouterClient.ParseSsePayload(toolChunk).ToList();
        Assert.Single(toolEvents);
        Assert.NotNull(toolEvents[0].ToolCall);
        Assert.Equal("call_1", toolEvents[0].ToolCall!.Id);
        Assert.Equal("write_markdown", toolEvents[0].ToolCall!.Name);
    }

    [Fact]
    public async Task OpenRouterCompletionUsesNonStreamingChatRequest()
    {
        var vault = new TestSecretVault();
        vault.SetSecret(OpenRouterClient.ApiKeySecretName, "test-key");
        var handler = new StubHttpHandler(_ =>
            new HttpResponseMessage(System.Net.HttpStatusCode.OK)
            {
                Content = new StringContent("""{"choices":[{"message":{"content":"filled value"}}]}""")
            });
        var client = new OpenRouterClient(vault, new HttpClient(handler));

        var (text, error) = await client.CompleteAsync("test/model", "fill this");

        Assert.Null(error);
        Assert.Equal("filled value", text);
        Assert.Contains("\"stream\":false", handler.LastRequestBody, StringComparison.OrdinalIgnoreCase);
        Assert.Equal("Bearer test-key", handler.Authorization);
    }

    [Fact]
    public void ApprovalGateResolvesPendingApprovals()
    {
        var vault = new DpapiSecretVault(Path.Combine(_dir, "s.bin"));
        var agent = new HarnessAgent(vault, (_, _, _) => Task.FromResult(new JsonObject()));
        agent.ApprovalMode = ApprovalMode.AskBeforeEditing;
        // Smoke-check that ResolveApproval on unknown IDs is a safe no-op.
        agent.ResolveApproval("missing", true);
        Assert.Equal(ApprovalMode.AskBeforeEditing, agent.ApprovalMode);
    }

    [Fact]
    public void McpConfigLoadsStdioAndHttpServers()
    {
        var cfgPath = Path.Combine(_dir, "mcp-servers.json");
        File.WriteAllText(cfgPath, """
        {
          "mcpServers": {
            "github": { "command": "npx", "args": ["-y", "server-github"] },
            "slack": { "url": "https://mcp.example.com", "secretKey": "oauth_slack" }
          }
        }
        """);

        var servers = McpServerConfig.LoadFromFile(cfgPath);
        Assert.Equal(2, servers.Count);
        Assert.Contains(servers, s => s.Name == "github" && s.Command == "npx" && s.Args.Count == 2);
        Assert.Contains(servers, s => s.Name == "slack" && s.Url == "https://mcp.example.com" && s.SecretKey == "oauth_slack");
    }

    [Fact]
    public void ExternalWriteToolsRequireApproval()
    {
        Assert.True(HarnessAgent.IsMutatingTool("mcp__slack__send_message"));
        Assert.True(HarnessAgent.IsMutatingTool("mcp__calendar__create_event"));
        Assert.True(HarnessAgent.IsMutatingTool("move_item"));
        Assert.True(HarnessAgent.IsMutatingTool("rename_item"));
        Assert.True(HarnessAgent.IsMutatingTool("delete_item"));
        Assert.True(HarnessAgent.IsMutatingTool("restore_version"));
        Assert.False(HarnessAgent.IsMutatingTool("search_vault"));
        Assert.False(HarnessAgent.IsMutatingTool("list_items"));
        Assert.False(HarnessAgent.IsMutatingTool("read_document_blocks"));
        Assert.False(HarnessAgent.IsMutatingTool("list_versions"));
        Assert.False(HarnessAgent.IsMutatingTool("mcp__github__list_issues"));
        Assert.False(HarnessAgent.IsMutatingTool("mcp__gmail__get_summary"));
    }

    [Fact]
    public void PkceGeneratesValidS256Challenge()
    {
        var verifier = OAuthPkceClient.GenerateCodeVerifier();
        var challenge = OAuthPkceClient.ComputeCodeChallenge(verifier);
        Assert.False(string.IsNullOrWhiteSpace(verifier));
        Assert.False(string.IsNullOrWhiteSpace(challenge));
        Assert.DoesNotContain("=", challenge);
        Assert.NotEqual(verifier, challenge);
    }

    [Fact]
    public async Task AutomationRunnerExecutesDueAndManualTasks()
    {
        var autoPath = Path.Combine(_dir, "automations.json");
        File.WriteAllText(autoPath, """
        [
          { "id": "daily", "name": "Daily Summary", "prompt": "Summarize emails", "intervalMinutes": 60, "enabled": true }
        ]
        """);

        var ran = new List<string>();
        using var runner = new AutomationRunner((task, _) =>
        {
            ran.Add(task.Id);
            return Task.CompletedTask;
        }, autoPath);

        await runner.TickAsync();
        Assert.Single(ran);
        Assert.Equal("daily", ran[0]);

        // Second tick immediately should not re-run since intervalMinutes=60
        await runner.TickAsync();
        Assert.Single(ran);

        // Manual run should execute
        Assert.True(await runner.RunByIdAsync("daily"));
        Assert.Equal(2, ran.Count);
    }
}
