using Templnote.Mcp;

using var server = new McpServer();
await server.RunAsync(Console.In, Console.Out);
