using System.Text.Json;
using Templnote.Plugins;
using Templnote.Engine;

if (args.Length == 0)
{
    Console.Error.WriteLine("usage: tnplugin-validate <plugin-dir> [<plugin-dir> ...]");
    return 2;
}
var result = Validator.Validate(args);
Console.WriteLine(result.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
return Json.Bool(Json.Get(result, "ok")) ? 0 : 1;
