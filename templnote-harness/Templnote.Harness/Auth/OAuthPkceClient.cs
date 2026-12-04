using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json.Nodes;
using Templnote.Harness.Secrets;

namespace Templnote.Harness.Auth;

public sealed record OAuthProviderConfig(
    string ProviderName,
    string AuthorizationEndpoint,
    string TokenEndpoint,
    string ClientId,
    string Scope);

public sealed class OAuthPkceClient
{
    private readonly ISecretVault _vault;
    private readonly HttpClient _http;

    public OAuthPkceClient(ISecretVault vault, HttpClient? httpClient = null)
    {
        _vault = vault;
        _http = httpClient ?? new HttpClient();
    }

    public static string GenerateCodeVerifier()
        => Base64Url(RandomNumberGenerator.GetBytes(32));

    public static string ComputeCodeChallenge(string verifier)
        => Base64Url(SHA256.HashData(Encoding.ASCII.GetBytes(verifier)));

    public async Task<bool> AuthorizeAsync(OAuthProviderConfig config, CancellationToken ct = default)
    {
        var port = GetFreeLoopbackPort();
        var redirectUri = $"http://127.0.0.1:{port}/callback";
        var verifier = GenerateCodeVerifier();
        var challenge = ComputeCodeChallenge(verifier);
        var state = Base64Url(RandomNumberGenerator.GetBytes(16));

        using var listener = new HttpListener();
        listener.Prefixes.Add($"http://127.0.0.1:{port}/");
        listener.Start();

        if (!Uri.TryCreate(config.AuthorizationEndpoint, UriKind.Absolute, out var authEndpointUri) ||
            (authEndpointUri.Scheme != Uri.UriSchemeHttps &&
             !(authEndpointUri.Scheme == Uri.UriSchemeHttp && authEndpointUri.IsLoopback)))
        {
            throw new InvalidOperationException("Invalid OAuth authorization endpoint scheme.");
        }

        var authUrl = $"{config.AuthorizationEndpoint}?response_type=code" +
                      $"&client_id={Uri.EscapeDataString(config.ClientId)}" +
                      $"&redirect_uri={Uri.EscapeDataString(redirectUri)}" +
                      $"&scope={Uri.EscapeDataString(config.Scope)}" +
                      $"&state={Uri.EscapeDataString(state)}" +
                      $"&code_challenge={Uri.EscapeDataString(challenge)}" +
                      $"&code_challenge_method=S256";

        Process.Start(new ProcessStartInfo(authUrl) { UseShellExecute = true });

        HttpListenerContext ctx;
        while (true)
        {
            ctx = await listener.GetContextAsync().WaitAsync(ct);
            if (string.Equals(ctx.Request.Url?.AbsolutePath, "/callback", StringComparison.OrdinalIgnoreCase))
                break;
            ctx.Response.StatusCode = 404;
            ctx.Response.Close();
        }
        var query = ctx.Request.QueryString;
        var code = query["code"];
        var returnedState = query["state"];

        var html = "<html><body><h3>Templnote connected. You can close this tab.</h3></body></html>";
        var buf = Encoding.UTF8.GetBytes(html);
        ctx.Response.ContentLength64 = buf.Length;
        await ctx.Response.OutputStream.WriteAsync(buf, ct);
        ctx.Response.Close();

        if (string.IsNullOrEmpty(code) || returnedState != state)
            return false;

        using var tokenReq = new HttpRequestMessage(HttpMethod.Post, config.TokenEndpoint)
        {
            Content = new FormUrlEncodedContent(new Dictionary<string, string>
            {
                ["grant_type"] = "authorization_code",
                ["code"] = code,
                ["redirect_uri"] = redirectUri,
                ["client_id"] = config.ClientId,
                ["code_verifier"] = verifier
            })
        };
        using var resp = await _http.SendAsync(tokenReq, ct);
        if (!resp.IsSuccessStatusCode) return false;

        var json = JsonNode.Parse(await resp.Content.ReadAsStringAsync(ct)) as JsonObject;
        var accessToken = json?["access_token"]?.GetValue<string>();
        if (string.IsNullOrEmpty(accessToken)) return false;

        _vault.SetSecret($"oauth_{config.ProviderName}", accessToken);
        if (json?["refresh_token"]?.GetValue<string>() is string refresh && refresh.Length > 0)
            _vault.SetSecret($"oauth_{config.ProviderName}_refresh", refresh);

        return true;
    }

    private static int GetFreeLoopbackPort()
    {
        using var l = new TcpListener(IPAddress.Loopback, 0);
        l.Start();
        return ((IPEndPoint)l.LocalEndpoint).Port;
    }

    private static string Base64Url(byte[] bytes)
        => Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');
}
