<#
.SYNOPSIS
    Export all Microsoft To Do lists, tasks and steps to one JSON file that Tickforge imports.

.DESCRIPTION
    Signs in with Microsoft's own Graph PowerShell module (read-only "Tasks.Read" permission),
    then saves every list with its tasks and steps. In Tickforge, use
    "Import from Microsoft To Do..." in the sidebar and pick the saved file.

    Needs PowerShell 7.5 or later, and once:
        Install-Module Microsoft.Graph.Authentication -Scope CurrentUser

.PARAMETER OutFile
    Where to save the export. Defaults to ms-todo-export.json in the current folder.

.EXAMPLE
    ./export-ms-todo.ps1 -OutFile ~/Downloads/todo.json
#>
param(
    [string] $OutFile = 'ms-todo-export.json'
)

$ErrorActionPreference = 'Stop'
Import-Module Microsoft.Graph.Authentication
Connect-MgGraph -Scopes 'Tasks.Read' -NoWelcome

# Follow Graph's paging links and return every item. Dates stay as text (-DateKind String) so
# they are written back exactly as Graph sent them.
function Get-AllPages([string] $Uri) {
    $items = [System.Collections.Generic.List[object]]::new()
    while ($Uri) {
        $page = Invoke-MgGraphRequest -Method GET -Uri $Uri -OutputType Json |
            ConvertFrom-Json -AsHashtable -DateKind String
        $items.AddRange([object[]] $page.value)
        $Uri = $page['@odata.nextLink']
    }
    # PowerShell unrolls returned arrays; callers wrap the call in @() to get an array back
    # even for one or no items.
    return $items.ToArray()
}

$lists = foreach ($list in @(Get-AllPages 'v1.0/me/todo/lists')) {
    Write-Host "Exporting $($list.displayName)"
    [ordered]@{
        displayName       = $list.displayName
        wellknownListName = $list.wellknownListName
        tasks             = @(Get-AllPages "v1.0/me/todo/lists/$($list.id)/tasks?`$expand=checklistItems")
    }
}

@{ value = @($lists) } | ConvertTo-Json -Depth 20 | Set-Content -Path $OutFile -Encoding utf8
Write-Host "Saved $OutFile"
