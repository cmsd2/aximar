;; A file beside the notebook never stands in for a package.
;;
;; Maxima starts in the notebook's folder, so a notebook can read and load
;; the files beside it.  But file_search looks for a name in the working
;; folder before it looks on any search path, so a file there named
;; stringproc would load in place of the stringproc package: when a cell
;; loads it, when Aximar's session setup loads it, or when a package loads
;; one of its own files by a relative name (ax-plots loads
;; ax_plotting.lisp).  A notebook shipped with such a file would run it,
;; and the trust check would see nothing in the notebook's cells.
;;
;; So file_search leaves the working folder out:
;;
;; - for a bare name, with no folder and no extension, such as stringproc,
;;   which names a package, and a package is on the search path
;; - for any relative name while a file outside the working folder is
;;   loading, such as a share or mxpm package, whose own files are on the
;;   search path too
;;
;; A name with an extension, such as helpers.mac, loaded from a cell or
;; from a file in the working folder, still finds the file there.
;;
;; It leaves the folder out while Maxima's own file_search runs: its check
;; for a file, file-exists-p, finds no file by a relative name, and
;; relative names resolve against a folder that doesn't exist.  The search
;; path's entries are absolute, so they find what they always found.  Both
;; are needed: GCL's probe-file reads a relative name in the process's
;; working folder whatever *default-pathname-defaults* holds, and SBCL may
;; reach a file without file-exists-p.
;;
;; Maxima's compiled code calls file_search's implementation directly
;; (defmfun's compiler macro), so the implementation is what gets wrapped,
;; or $file_search itself in a Maxima without one.
;;
;; Loaded as one :lisp line when each Maxima process starts, before
;; anything loads a package.  No semicolons, even in strings, and comments
;; must take whole lines: see plotting::lisp_stdin_line.

(defvar *ax-file-search-function*
  (let ((impl (find-symbol "FILE_SEARCH-IMPL" :maxima)))
    (if (and impl (fboundp impl)) impl '$file_search)))

(defvar *ax-file-search-original* (symbol-function *ax-file-search-function*))

(defvar *ax-no-folder*
  (make-pathname :directory '(:absolute "aximar-no-such-folder") :name nil :type nil))

;; True while a file_search leaves the working folder out
(defvar *ax-leave-folder-out* nil)

;; Whether NAME, a string or a pathname, is relative to the working folder
(defun ax-relative-name-p (name)
  (let ((p (ignore-errors (pathname name))))
    (and p (not (eq (car (pathname-directory p)) :absolute)))))

(when (fboundp 'file-exists-p)
  (defvar *ax-file-exists-original* (symbol-function 'file-exists-p))
  (setf (symbol-function 'file-exists-p)
        (lambda (name)
          (if (and *ax-leave-folder-out* (ax-relative-name-p name))
              nil
              (funcall *ax-file-exists-original* name)))))

;; The name file_search was given, as a string, the way it reads it
(defun ax-file-search-name (name)
  (cond ((stringp name) name)
        ((pathnamep name) (namestring name))
        ((and name (symbolp name))
         (let ((s (symbol-name name)))
           (if (and (plusp (length s)) (char= (char s 0) #\$))
               (subseq (print-invert-case name) 1)
               s)))))

;; Whether a file outside the working folder is loading
(defun ax-loading-outside-folder-p ()
  (and $load_pathname
       (let ((loading (ignore-errors (truename $load_pathname)))
             (here (ignore-errors (truename "./"))))
         (or (null loading)
             (null here)
             (let ((a (pathname-directory loading))
                   (b (pathname-directory here)))
               (not (and (>= (length a) (length b))
                         (equalp (subseq a 0 (length b)) b))))))))

;; Whether file_search should leave the working folder out for NAME
(defun ax-leave-folder-out-p (name)
  (let* ((s (ax-file-search-name name))
         (p (and s (plusp (length s)) (ignore-errors (pathname s)))))
    (and p
         (ax-relative-name-p p)
         (or (and (null (pathname-directory p)) (null (pathname-type p)))
             (ax-loading-outside-folder-p)))))

(setf (symbol-function *ax-file-search-function*)
      (lambda (name &rest more)
        (if (ax-leave-folder-out-p name)
            (let ((*ax-leave-folder-out* t)
                  (*default-pathname-defaults* *ax-no-folder*))
              (apply *ax-file-search-original* name more))
            (apply *ax-file-search-original* name more))))
