// Command generate-redaction translates the single Go privacy-scale formula
// into the browser demo's pure helper. It deliberately accepts only the small
// numeric expression used here; unsupported edits fail rather than drift.
package main

import (
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"os"
	"strings"
)

func main() {
	source, err := os.ReadFile("redaction.go")
	if err == nil {
		var generated []byte
		generated, err = generate(source)
		if err == nil {
			err = os.WriteFile("src/redaction-block-size.ts", generated, 0o644)
		}
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "generate-redaction:", err)
		os.Exit(1)
	}
}

func generate(source []byte) ([]byte, error) {
	file, err := parser.ParseFile(token.NewFileSet(), "redaction.go", source, 0)
	if err != nil {
		return nil, err
	}
	for _, declaration := range file.Decls {
		fn, ok := declaration.(*ast.FuncDecl)
		if !ok || fn.Name.Name != "redactionBlockSize" {
			continue
		}
		if fn.Recv != nil || fn.Body == nil || len(fn.Body.List) != 1 ||
			len(fn.Type.Params.List) != 1 || len(fn.Type.Params.List[0].Names) != 2 ||
			fn.Type.Params.List[0].Names[0].Name != "w" || fn.Type.Params.List[0].Names[1].Name != "h" ||
			!isIdentifier(fn.Type.Params.List[0].Type, "int") || fn.Type.Results == nil ||
			len(fn.Type.Results.List) != 1 || !isIdentifier(fn.Type.Results.List[0].Type, "int") {
			return nil, fmt.Errorf("redactionBlockSize must be func(w, h int) int with one return expression")
		}
		ret, ok := fn.Body.List[0].(*ast.ReturnStmt)
		if !ok || len(ret.Results) != 1 {
			return nil, fmt.Errorf("redactionBlockSize must contain one return expression")
		}
		expression, err := translate(ret.Results[0])
		if err != nil {
			return nil, err
		}
		return []byte("// Code generated from redaction.go by bun run generate. DO NOT EDIT.\n\n" +
			"export function redactionBlockSize(w: number, h: number): number {\n  return " + expression + ";\n}\n"), nil
	}
	return nil, fmt.Errorf("redactionBlockSize function not found")
}

func isIdentifier(expression ast.Expr, name string) bool {
	identifier, ok := expression.(*ast.Ident)
	return ok && identifier.Name == name
}

func translate(expression ast.Expr) (string, error) {
	switch expression := expression.(type) {
	case *ast.BasicLit:
		if expression.Kind == token.INT || expression.Kind == token.FLOAT {
			return expression.Value, nil
		}
	case *ast.Ident:
		if expression.Name == "w" || expression.Name == "h" {
			return expression.Name, nil
		}
	case *ast.BinaryExpr:
		if expression.Op == token.QUO {
			// JavaScript division is floating-point. Require the explicit Go
			// cast here so an integer-division edit cannot silently diverge.
			cast, ok := expression.X.(*ast.CallExpr)
			if !ok || !isIdentifier(cast.Fun, "float64") || len(cast.Args) != 1 {
				return "", fmt.Errorf("formula division must explicitly convert its numerator to float64")
			}
			left, err := translate(expression.X)
			if err != nil {
				return "", err
			}
			right, err := translate(expression.Y)
			return "(" + left + " / " + right + ")", err
		}
	case *ast.CallExpr:
		name := ""
		if fn, ok := expression.Fun.(*ast.Ident); ok {
			switch fn.Name {
			case "min", "max":
				name = "Math." + fn.Name
			case "float64":
				if len(expression.Args) == 1 {
					return translate(expression.Args[0])
				}
			case "int":
				// Removing an integer cast is safe only after rounding. A future
				// truncating cast must explicitly extend this translator first.
				if len(expression.Args) == 1 {
					if call, ok := expression.Args[0].(*ast.CallExpr); ok && isRound(call.Fun) {
						return translate(call)
					}
				}
			}
		} else if isRound(expression.Fun) {
			name = "Math.round"
		}
		if name != "" && expression.Ellipsis == token.NoPos {
			if (name == "Math.round" && len(expression.Args) != 1) ||
				(name != "Math.round" && len(expression.Args) != 2) {
				return "", fmt.Errorf("unsupported argument count for %s", name)
			}
			arguments := make([]string, len(expression.Args))
			for i, argument := range expression.Args {
				var err error
				arguments[i], err = translate(argument)
				if err != nil {
					return "", err
				}
			}
			return name + "(" + strings.Join(arguments, ", ") + ")", nil
		}
	}
	return "", fmt.Errorf("unsupported redaction formula expression %T", expression)
}

func isRound(expression ast.Expr) bool {
	selector, ok := expression.(*ast.SelectorExpr)
	return ok && isIdentifier(selector.X, "math") && selector.Sel.Name == "Round"
}
