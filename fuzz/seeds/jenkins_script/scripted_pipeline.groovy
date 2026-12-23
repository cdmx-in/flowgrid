node('linux-x86') {
  stage('Build') { sh 'make' }
  stage('Test') { sh 'make test' }
}
