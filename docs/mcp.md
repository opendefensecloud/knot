# Connect an AI agent (MCP)

knot is an [MCP](https://modelcontextprotocol.io) server. An AI agent such as
Claude Code can search your pages, read them and write down what it learned,
so knot becomes a memory you, your team and your agents share.

The address is `<your knot URL>/api/mcp`. There is nothing to install or turn
on. An agent signs in with a knot API key.

## Set it up

1. Create an API key. The agent acts as the key's user, and page history and
   comments show that name.
   - **For yourself:** Settings → API keys.
   - **For a team's agent:** let a workspace owner add a bot under Members and
     create the key there. Give each agent its own bot, so you can tell who
     wrote what.
2. Choose what the key may do:

   | Scopes | The agent can |
   |--------|---------------|
   | `read` | search, browse and read |
   | `read`, `create`, `update` | also create pages, append to them and comment |

   `delete` is never needed. To keep an agent to one project, choose a page
   under "Pages": the key then reaches only that page and its subpages.
3. Connect the agent. For Claude Code:

   ```bash
   read -rs KNOT_API_KEY   # paste the key; this keeps it out of the shell history
   claude mcp add --scope user --transport http knot https://knot.example.com/api/mcp \
     --header "Authorization: Bearer $KNOT_API_KEY"
   ```

   `--scope user` connects knot in all your projects. Claude Code stores the
   key in its configuration file. To share the connection in a repository
   instead, put it in `.mcp.json` and leave the key in each person's
   environment:

   ```json
   {
     "mcpServers": {
       "knot": {
         "type": "http",
         "url": "https://knot.example.com/api/mcp",
         "headers": { "Authorization": "Bearer ${KNOT_API_KEY}" }
       }
     }
   }
   ```

Other MCP clients work too, if they speak Streamable HTTP and can send an
`Authorization` header. Clients that only sign in with OAuth, such as custom
connectors on claude.ai, can't connect yet.

## Tools

| Tool | What it does | Scopes |
|------|--------------|--------|
| `search` | Finds pages whose title, or whose text, contains every word. | `read` |
| `list_pages` | Lists the top-level pages, or a page's subpages. | `read` |
| `read_page` | Returns a page as Markdown. | `read` |
| `create_page` | Creates a page, with content if given. | `create`, with content also `update` |
| `append_to_page` | Adds Markdown to the end of a page. | `update` |
| `add_comment` | Comments on a page. | `create` |

No tool replaces, moves or deletes content, so an agent can't overwrite what
someone else wrote. What it added can be undone in the page history.

Every call is checked like any other API call: page access, restricted pages,
the key's scopes and pages, rate limits and quotas.

## Get an agent to use it

knot tells connected agents to search before a task, to write down what others
will need, and to link pages as `[Title](knot://doc/<id>)`. Agents follow this
more reliably when your own instructions say it too, for example in
`CLAUDE.md`:

```markdown
knot is our shared memory. Search it before you start a task. When you learn
something the next person will need (a decision and its reason, a fix, a
how-to), add it to the page that covers it, or create one under "Notes".
Link pages as [Title](knot://doc/<id>), not by their web address.
```

An agent reads pages that others wrote. Someone who can edit a page can
therefore try to steer agents that read it. Limit what an agent may do outside
knot accordingly, and give it a key for only the pages it needs.

## Protocol

Streamable HTTP, protocol versions 2025-11-25 and 2025-06-18, tools only. The
server keeps no session and opens no event stream: `POST` answers with JSON,
`GET` with 405. Clients of the 2026-07-28 revision connect by falling back to
`initialize`.

| Answer | Meaning |
|--------|---------|
| `401 api_key.required` | No API key was sent. |
| `401 api_key.invalid` | The key is wrong, expired or revoked. |
| `403 mcp.bad_origin` | The call came from a web page on another address than `KNOT_BASE_URL`. |

A tool that fails answers with `isError: true` and the reason in words, for
example the scope the key lacks.
